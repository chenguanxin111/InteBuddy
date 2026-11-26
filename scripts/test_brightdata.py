import argparse
import getpass
import json
import os
import socket
import sys
import time
import urllib.error
import urllib.request

ENDPOINT = "https://api.brightdata.com/request"
HOST = "api.brightdata.com"


def mask(secret):
    if not secret:
        return "(empty)"
    if len(secret) <= 8:
        return "*" * len(secret)
    return f"{secret[:4]}{'*' * (len(secret) - 8)}{secret[-4:]}"


def check_tcp(host, port, timeout):
    try:
        start = time.perf_counter()
        with socket.create_connection((host, port), timeout=timeout):
            pass
        return True, time.perf_counter() - start, None
    except OSError as exc:
        return False, 0.0, exc


def build_payload(zone, url):
    return json.dumps(
        {"zone": zone, "url": url, "format": "json", "data_format": "parsed"},
        ensure_ascii=False,
    ).encode("utf-8")


def call_api(api_key, payload, timeout):
    req = urllib.request.Request(
        ENDPOINT,
        data=payload,
        method="POST",
        headers={
            "Content-Type": "application/json",
            "Authorization": f"Bearer {api_key}",
        },
    )
    start = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read()
            return resp.status, resp.headers.get("Content-Type", ""), raw, time.perf_counter() - start, None
    except urllib.error.HTTPError as exc:
        raw = exc.read()
        return exc.code, exc.headers.get("Content-Type", "") if exc.headers else "", raw, time.perf_counter() - start, None
    except urllib.error.URLError as exc:
        return None, "", b"", time.perf_counter() - start, exc.reason
    except socket.timeout:
        return None, "", b"", time.perf_counter() - start, "socket timeout"


def preview(raw, limit):
    text = raw.decode("utf-8", errors="replace")
    try:
        parsed = json.loads(text)
    except json.JSONDecodeError:
        return text[:limit]
    return json.dumps(parsed, ensure_ascii=False, indent=2)[:limit]


def main():
    parser = argparse.ArgumentParser(description="Test Bright Data request API connectivity")
    parser.add_argument("--api-key", default=os.environ.get("BRIGHTDATA_API_KEY"))
    parser.add_argument("--zone", default="serp_api1")
    parser.add_argument("--url", default="https://www.google.com/search?q=pizza")
    parser.add_argument("--timeout", type=float, default=60.0)
    parser.add_argument("--limit", type=int, default=2000)
    args = parser.parse_args()

    api_key = args.api_key
    if not api_key:
        api_key = getpass.getpass("Bright Data API key: ").strip()
    if not api_key:
        print("ERROR: no API key provided")
        return 2

    print(f"Endpoint : {ENDPOINT}")
    print(f"Zone     : {args.zone}")
    print(f"URL      : {args.url}")
    print(f"API key  : {mask(api_key)}")
    print("-" * 60)

    ok, tcp_elapsed, tcp_err = check_tcp(HOST, 443, min(args.timeout, 10.0))
    if ok:
        print(f"[TCP] {HOST}:443 reachable in {tcp_elapsed:.2f}s")
    else:
        print(f"[TCP] {HOST}:443 FAILED: {tcp_err}")
        print("Check DNS / proxy / firewall before retrying.")
        return 2

    status, content_type, raw, elapsed, err = call_api(api_key, build_payload(args.zone, args.url), args.timeout)
    if err is not None:
        print(f"[HTTP] request error after {elapsed:.2f}s: {err}")
        return 2

    print(f"[HTTP] status={status} elapsed={elapsed:.2f}s content-type={content_type}")
    body = preview(raw, args.limit)
    print("-" * 60)
    print(body if body else "(empty body)")

    if status == 200:
        print("-" * 60)
        print("RESULT: OK - API reachable and credentials accepted")
        return 0
    if status in (401, 403):
        print("RESULT: auth failed - check the API key")
        return 1
    if status == 400:
        print("RESULT: bad request - check zone name / parameters")
        return 1
    if status == 429:
        print("RESULT: rate limited or out of credits")
        return 1
    print(f"RESULT: unexpected status {status}")
    return 1


if __name__ == "__main__":
    sys.exit(main())
