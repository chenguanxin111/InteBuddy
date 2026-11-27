import argparse
import concurrent.futures
import re
import socket
import ssl
import sys
import time
import urllib.error
import urllib.request
import xml.etree.ElementTree as ET
from dataclasses import dataclass
from pathlib import Path

USER_AGENT = (
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) InteBuddy/0.1 Safari/537.36"
)
ACCEPT = "application/rss+xml, application/atom+xml, application/xml, text/xml;q=0.9, */*;q=0.5"
TIMEOUT = 8
MAX_BODY = 2 * 1024 * 1024
WAF_MARKERS = (
    "__waf_verification_challenge",
    "正在进行安全检测",
    "cf-chl",
    "just a moment",
    "attention required",
    "access denied",
    "captcha",
)


@dataclass
class Feed:
    name: str
    url: str


@dataclass
class Result:
    name: str
    url: str
    final_url: str
    status: str
    http: str
    content_type: str
    detail: str
    elapsed: float


def extract_feeds(md_path):
    feeds = []
    current = ""
    text = Path(md_path).read_text(encoding="utf-8")
    for raw in text.splitlines():
        line = raw.strip()
        if line.startswith("- "):
            current = line[2:].strip()
        for m in re.finditer(r"https?://[^\s\)\]\>\"']+", line):
            url = m.group(0).rstrip(".,;:，。；：、")
            if url not in [f.url for f in feeds]:
                feeds.append(Feed(current or url, url))
    return feeds


def local(tag):
    return tag.rsplit("}", 1)[-1].rsplit(":", 1)[-1].lower()


def child_text(el, name):
    for c in el:
        if local(c.tag) == name:
            return (c.text or "").strip()
    return ""


def parse_feed(body):
    try:
        root = ET.fromstring(body)
    except ET.ParseError as e:
        return None, f"XML 解析失败: {e}"

    feed_title = ""
    items = []
    root_local = local(root.tag)
    if root_local == "rss":
        channel = None
        for c in root:
            if local(c.tag) == "channel":
                channel = c
                break
        container = channel if channel is not None else root
        feed_title = child_text(container, "title")
        for c in container:
            if local(c.tag) == "item":
                items.append(c)
    elif root_local == "feed":
        feed_title = child_text(root, "title")
        for c in root:
            if local(c.tag) == "entry":
                items.append(c)
    elif root_local == "rdf":
        for c in root.iter():
            if local(c.tag) == "channel" and not feed_title:
                feed_title = child_text(c, "title")
            if local(c.tag) == "item":
                items.append(c)
    else:
        return None, f"根节点不是 rss/feed/rdf: <{root_local}>"

    valid = 0
    latest = ""
    for it in items:
        title = child_text(it, "title")
        link = ""
        for c in it:
            if local(c.tag) == "link":
                href = c.attrib.get("href", "").strip()
                if href:
                    link = href
                    break
                if (c.text or "").strip():
                    link = c.text.strip()
                    break
        guid = child_text(it, "guid") or child_text(it, "id")
        ok_link = bool(link) or guid.startswith("http://") or guid.startswith("https://")
        if title and ok_link:
            valid += 1
            if not latest:
                latest = title
    return (feed_title, valid, latest), None


def make_context(insecure):
    if insecure:
        ctx = ssl.create_default_context()
        ctx.check_hostname = False
        ctx.verify_mode = ssl.CERT_NONE
        return ctx
    try:
        import certifi
        return ssl.create_default_context(cafile=certifi.where())
    except Exception:
        return ssl.create_default_context()


def probe(feed, insecure=False):
    started = time.perf_counter()
    req = urllib.request.Request(feed.url, headers={"User-Agent": USER_AGENT, "Accept": ACCEPT})
    ctx = make_context(insecure)
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT, context=ctx) as resp:
            final_url = resp.geturl()
            status = resp.status
            ct = resp.headers.get("Content-Type", "") or ""
            chunks = []
            total = 0
            while True:
                chunk = resp.read(65536)
                if not chunk:
                    break
                remain = MAX_BODY - total
                if remain <= 0:
                    break
                chunks.append(chunk[:remain])
                total += len(chunks[-1])
            body = b"".join(chunks)
            elapsed = time.perf_counter() - started
    except urllib.error.HTTPError as e:
        return Result(feed.name, feed.url, feed.url, "HTTP_ERROR", str(e.code), "", f"HTTP {e.reason}", time.perf_counter() - started)
    except urllib.error.URLError as e:
        reason = str(e.reason)
        kind = "TIMEOUT" if "timed out" in reason.lower() else "NETWORK_ERROR"
        return Result(feed.name, feed.url, feed.url, kind, "-", "", reason, time.perf_counter() - started)
    except socket.timeout:
        return Result(feed.name, feed.url, feed.url, "TIMEOUT", "-", "", "socket timeout", time.perf_counter() - started)
    except Exception as e:
        return Result(feed.name, feed.url, feed.url, "NETWORK_ERROR", "-", "", f"{type(e).__name__}: {e}", time.perf_counter() - started)

    if b"\x00" in body[:1024]:
        return Result(feed.name, feed.url, final_url, "BINARY", str(status), ct, "响应为二进制", elapsed)

    text = body.decode("utf-8", errors="replace")
    head = text.lstrip("\ufeff \t\r\n")[:256].lower()
    ct_l = ct.lower()
    looks_feed = (
        any(x in ct_l for x in ("application/rss", "application/atom", "text/xml", "application/xml", "+xml"))
        or head.startswith("<?xml")
        or head.startswith("<rss")
        or head.startswith("<feed")
        or head.startswith("<rdf")
    )
    lowered = text[:4096].lower()
    blocked = any(m in lowered for m in WAF_MARKERS)

    if looks_feed:
        parsed, err = parse_feed(text)
        if err:
            return Result(feed.name, feed.url, final_url, "PARSE_ERROR", str(status), ct, err, elapsed)
        feed_title, valid, latest = parsed
        if valid == 0:
            return Result(feed.name, feed.url, final_url, "EMPTY", str(status), ct, f"可解析但 0 条有效条目（频道: {feed_title or '?'}）", elapsed)
        detail = f"{valid} 条有效条目"
        if feed_title:
            detail += f" | 频道: {feed_title}"
        if latest:
            detail += f" | 最新: {latest[:60]}"
        return Result(feed.name, feed.url, final_url, "OK", str(status), ct, detail, elapsed)

    if blocked:
        return Result(feed.name, feed.url, final_url, "BLOCKED", str(status), ct, "反爬/WAF 挑战页", elapsed)
    snippet = re.sub(r"\s+", " ", text[:160]).strip()
    return Result(feed.name, feed.url, final_url, "NOT_FEED", str(status), ct, f"非 RSS/Atom: {snippet}", elapsed)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--file", default="docs/RSS订阅源整理_全球与中国大陆.md")
    parser.add_argument("--workers", type=int, default=6)
    parser.add_argument("--insecure", action="store_true")
    parser.add_argument("--json", default="")
    args = parser.parse_args()

    feeds = extract_feeds(args.file)
    print(f"共发现 {len(feeds)} 个 RSS 地址，开始探测（UA/8s/2MB/需≥1条有效条目，同项目 validate_feed_url）\n")

    results = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=args.workers) as ex:
        futures = {ex.submit(probe, f, args.insecure): f for f in feeds}
        for fut in concurrent.futures.as_completed(futures):
            results.append(fut.result())

    order = {f.url: i for i, f in enumerate(feeds)}
    results.sort(key=lambda r: order.get(r.url, 999))

    icon = {"OK": "OK ", "EMPTY": "EMP", "NOT_FEED": "HTML", "BLOCKED": "WAF", "PARSE_ERROR": "ERR", "HTTP_ERROR": "HTTP", "TIMEOUT": "TMO", "NETWORK_ERROR": "NET", "BINARY": "BIN"}
    print(f"{'#':>2}  {'状态':<4} {'HTTP':<4} {'耗时':>6}  名称 / 地址")
    print("-" * 110)
    for i, r in enumerate(results, 1):
        print(f"{i:>2}  {icon.get(r.status, r.status):<4} {r.http:<4} {r.elapsed:>5.1f}s  {r.name}")
        print(f"      {r.url}")
        print(f"      -> {r.detail}")
        if r.final_url and r.final_url != r.url:
            print(f"      -> 重定向到 {r.final_url}")
        print()

    counts = {}
    for r in results:
        counts[r.status] = counts.get(r.status, 0) + 1
    print("=" * 110)
    print("汇总:", ", ".join(f"{k}={v}" for k, v in sorted(counts.items(), key=lambda x: -x[1])))

    if args.json:
        import json
        Path(args.json).write_text(
            json.dumps([r.__dict__ for r in results], ensure_ascii=False, indent=2), encoding="utf-8"
        )
        print(f"已写入 {args.json}")


if __name__ == "__main__":
    sys.exit(main())
