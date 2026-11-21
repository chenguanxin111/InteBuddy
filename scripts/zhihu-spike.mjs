// 知乎开放平台搜索接口最小验证脚本
//
// 用法：
//   node scripts/zhihu-spike.mjs "大模型"
//   node scripts/zhihu-spike.mjs "认证赛事" 5
//
// 密钥来源（按优先级）：
//   1. 环境变量 ZHIHU_ACCESS_SECRET
//   2. 项目根目录 .env.local 中的 ZHIHU_ACCESS_SECRET=...
//
// 说明：只做连通性与字段验证，不写入任何数据。

import { readFileSync, existsSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const BASE = "https://developer.zhihu.com/api/v1/content";

function loadSecret() {
  if (process.env.ZHIHU_ACCESS_SECRET) return process.env.ZHIHU_ACCESS_SECRET.trim();
  const file = resolve(ROOT, ".env.local");
  if (existsSync(file)) {
    const m = readFileSync(file, "utf8").match(/^ZHIHU_ACCESS_SECRET\s*=\s*(.+)$/m);
    if (m) return m[1].trim().replace(/^["']|["']$/g, "");
  }
  return "";
}

function stripTags(s) {
  return String(s ?? "").replace(/<[^>]+>/g, "").replace(/\s+/g, " ").trim();
}

async function call(path, params, secret) {
  const url = new URL(`${BASE}/${path}`);
  for (const [k, v] of Object.entries(params)) url.searchParams.set(k, String(v));

  const started = Date.now();
  const res = await fetch(url, {
    headers: {
      Authorization: `Bearer ${secret}`,
      "X-Request-Timestamp": String(Math.floor(Date.now() / 1000)),
      "Content-Type": "application/json",
      Accept: "application/json",
    },
  });
  const ms = Date.now() - started;
  const text = await res.text();

  let json = null;
  try {
    json = JSON.parse(text);
  } catch {
    json = null;
  }
  return { status: res.status, ms, text, json };
}

function report(label, result) {
  console.log(`\n=== ${label} ===`);
  console.log(`HTTP ${result.status} · ${result.ms}ms`);

  if (!result.json) {
    console.log("返回不是 JSON，前 300 字：");
    console.log(result.text.slice(0, 300));
    return false;
  }

  const top = Object.keys(result.json);
  console.log(`顶层字段: ${top.join(", ")}`);

  const code = result.json.code ?? result.json.Code;
  const msg = result.json.msg ?? result.json.Message ?? result.json.message ?? "";
  console.log(`业务码: code=${code} msg=${stripTags(msg)}`);

  const data = result.json.data ?? result.json.Data ?? {};
  const items = data.Items ?? data.items ?? [];
  console.log(`Data 字段: ${Object.keys(data).join(", ") || "(空)"}`);
  console.log(`条目数: ${items.length}`);

  if (items.length) {
    console.log("字段清单: " + Object.keys(items[0]).join(", "));
    const first = items[0];
    if (first.EditTime !== undefined) {
      console.log(`EditTime 示例: ${first.EditTime}（类型 ${typeof first.EditTime}）`);
    }
    items.slice(0, 3).forEach((it, i) => {
      console.log(
        `  ${i + 1}. ${stripTags(it.Title)} | ${it.ContentType ?? "-"} | ` +
          `${it.AuthorName ?? "-"} | 赞 ${it.VoteUpCount ?? "-"} | 评 ${it.CommentCount ?? "-"}`
      );
      console.log(`     ${it.Url}`);
      const summary = stripTags(it.ContentText);
      if (summary) console.log(`     ${summary.slice(0, 80)}${summary.length > 80 ? "…" : ""}`);
    });
  }

  return code === 0 || code === "0";
}

// 边界探测：Count 上限、时间过滤、直答接口
async function probe(query, secret) {
  console.log("\n########## 边界探测 ##########");

  for (const [label, path, count] of [
    ["站内 Count=20（超上限）", "zhihu_search", 20],
    ["全网 Count=30（超上限）", "global_search", 30],
  ]) {
    const r = await call(path, { Query: query, Count: count }, secret);
    const items = r.json?.Data?.Items ?? [];
    console.log(
      `${label}: HTTP ${r.status} · Code=${r.json?.Code} · 实际返回 ${items.length} 条 · ` +
        `Message=${String(r.json?.Message ?? "").slice(0, 40)}`
    );
  }

  const since = Math.floor(Date.now() / 1000) - 7 * 86400;
  const r2 = await call(
    "global_search",
    { Query: query, Count: 10, Filter: `publish_time>=${since}` },
    secret
  );
  const items2 = r2.json?.Data?.Items ?? [];
  const times = items2.map((it) => it.EditTime ?? it.CreateTime).filter((v) => v !== undefined);
  console.log(
    `全网时间过滤 publish_time>=7天前: HTTP ${r2.status} · Code=${r2.json?.Code} · ` +
      `返回 ${items2.length} 条 · 时间示例 [${times.slice(0, 3).join(", ")}]`
  );

  const started = Date.now();
  const res = await fetch("https://developer.zhihu.com/v1/chat/completions", {
    method: "POST",
    headers: {
      Authorization: `Bearer ${secret}`,
      "X-Request-Timestamp": String(Math.floor(Date.now() / 1000)),
      "Content-Type": "application/json",
    },
    body: JSON.stringify({
      model: "zhida-fast-1p5",
      messages: [{ role: "user", content: "用两句话说明大模型中的注意力汇聚现象" }],
      stream: false,
    }),
  });
  const text = await res.text();
  let j = null;
  try {
    j = JSON.parse(text);
  } catch {
    j = null;
  }
  const content = j?.choices?.[0]?.message?.content ?? "";
  console.log(
    `直答 zhida-fast-1p5: HTTP ${res.status} · ${Date.now() - started}ms · ` +
      `顶层字段 ${j ? Object.keys(j).join(", ") : "非 JSON"} · 回答 ${content.length} 字`
  );
  if (content) console.log("回答摘录: " + content.replace(/\s+/g, " ").slice(0, 140));
  if (!j) console.log("原始返回前 200 字: " + text.slice(0, 200));
}

async function main() {
  const query = process.argv[2] || "大模型";
  const count = Number(process.argv[3] || 5);

  const secret = loadSecret();
  if (!secret) {
    console.error("未找到密钥。请任选一种方式提供：");
    console.error("  1) 设置环境变量：$env:ZHIHU_ACCESS_SECRET=\"你的 Access Secret\"");
    console.error("  2) 在项目根目录创建 .env.local，写入：ZHIHU_ACCESS_SECRET=你的 Access Secret");
    process.exit(1);
  }

  console.log(`查询词: ${query} · Count=${count}`);
  console.log(`密钥: 已加载（长度 ${secret.length}，末尾 ${secret.slice(-4)}）`);

  const cases = [
    ["站内搜索 zhihu_search", "zhihu_search", { Query: query, Count: Math.min(count, 10) }],
    ["全网搜索 global_search", "global_search", { Query: query, Count: Math.min(count, 20) }],
  ];

  let ok = 0;
  for (const [label, path, params] of cases) {
    try {
      const result = await call(path, params, secret);
      if (report(label, result)) ok += 1;
    } catch (err) {
      console.log(`\n=== ${label} ===`);
      console.log(`请求失败: ${err?.message || err}`);
    }
  }

  console.log(`\n结果: ${ok}/2 个接口返回成功`);

  if (process.argv.includes("--probe")) {
    try {
      await probe(query, secret);
    } catch (err) {
      console.log("探测失败: " + (err?.message || err));
    }
  }

  process.exit(ok === 2 ? 0 : 1);
}

main();
