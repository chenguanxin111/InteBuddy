import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import "./App.css";

type AppInfo = {
  name: string;
  version: string;
  dataDir: string;
};

export default function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    invoke<AppInfo>("app_info")
      .then(setInfo)
      .catch((e) => setError(String(e)));
  }, []);

  return (
    <main className="shell">
      <header>
        <h1>InteBuddy</h1>
        <p className="sub">M0 空壳：窗口、托盘与本地存储</p>
      </header>

      <section className="card">
        <h2>运行状态</h2>
        {error ? <p className="err">读取状态失败：{error}</p> : null}
        <dl>
          <dt>版本</dt>
          <dd>{info?.version ?? "读取中…"}</dd>
          <dt>数据目录</dt>
          <dd className="path">{info?.dataDir ?? "读取中…"}</dd>
        </dl>
      </section>

      <section className="card">
        <h2>本阶段验证点</h2>
        <ol>
          <li>关闭窗口后进程仍在托盘，单击托盘图标可重新显示。</li>
          <li>调整窗口尺寸与位置，重启后恢复。</li>
          <li>数据目录下生成 intebuddy.db 与 intebuddy.log。</li>
        </ol>
      </section>
    </main>
  );
}
