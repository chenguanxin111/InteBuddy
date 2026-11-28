import { useEffect, useState } from "react";
import type { TaskRow, Watchlist, Workspace } from "../types";
import { SOURCE_LABEL, taskFreqText } from "../types";

type Props = {
  workspace: Workspace;
  selectionKind: "today" | "task" | "watchlist";
  selectedTaskId: number | null;
  selectedWatchlistId: number | null;
  tasks: TaskRow[];
  runningTaskIds: number[];
  watchlists: Watchlist[];
  taskbarOpen: boolean;
  onWorkspaceChange: (workspace: Workspace) => void;
  onToggleTaskbar: () => void;
  onSelectToday: () => void;
  onSelectTask: (task: TaskRow) => void;
  onAddTaskContext: (task: TaskRow) => void;
  onSelectWatchlist: (id: number) => void;
  onOpenWatchlistImport: () => void;
  onNewWatchlistInChat: () => void;
  onNewTaskInChat: () => void;
  onManualCreateTask: () => void;
};

export default function Sidebar({
  workspace,
  selectionKind,
  selectedTaskId,
  selectedWatchlistId,
  tasks,
  runningTaskIds,
  watchlists,
  taskbarOpen,
  onWorkspaceChange,
  onToggleTaskbar,
  onSelectToday,
  onSelectTask,
  onAddTaskContext,
  onSelectWatchlist,
  onOpenWatchlistImport,
  onNewWatchlistInChat,
  onNewTaskInChat,
  onManualCreateTask,
}: Props) {
  const [addMenu, setAddMenu] = useState<"task" | "watchlist" | null>(null);

  useEffect(() => {
    if (!addMenu) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") setAddMenu(null);
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [addMenu]);
  if (!taskbarOpen) {
    return (
      <button
        type="button"
        className="sidebar-reopen-btn"
        title="展开侧边栏（Ctrl+B）"
        aria-label="展开侧边栏"
        onClick={onToggleTaskbar}
      >
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.75"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <rect x="3" y="4" width="18" height="16" rx="2.5" />
          <path d="M9 4v16" />
          <path d="m13 9 3 3-3 3" />
        </svg>
      </button>
    );
  }

  return (
    <aside className="notion-sidebar" aria-label="主导航">
      <header className="ns-head">
        <div className="ns-brand">
          <span className="ns-logo" aria-hidden="true">
            <svg
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth={1.9}
              strokeLinecap="round"
              strokeLinejoin="round"
            >
              <path d="M8.8 3.4h6.6a5.2 5.2 0 0 1 5.2 5.2v5.4a5.2 5.2 0 0 1-5.2 5.2H9.6c-.95 0-1.85-.25-2.6-.7l-2.5.95c-.6.23-1.1-.4-.85-.95l.7-1.75a5.3 5.3 0 0 1-.85-2.75V8.6a5.2 5.2 0 0 1 5.2-5.2Z" />
              <path d="M8.4 8.2a7.7 7.7 0 0 1 7.7 7.7" />
              <path d="M8.4 11.6a4.3 4.3 0 0 1 4.3 4.3" />
              <circle cx="8.4" cy="15.9" r="1.2" fill="currentColor" stroke="none" />
            </svg>
          </span>
          <span className="ns-brand-name">InteBuddy</span>
        </div>
        <button
          type="button"
          className="ns-icon-btn"
          title="收起侧边栏（Ctrl+B）"
          aria-label="收起侧边栏"
          onClick={onToggleTaskbar}
        >
          <svg
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.75"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <rect x="3" y="4" width="18" height="16" rx="2.5" />
            <path d="M9 4v16" />
            <path d="m15 9-3 3 3 3" />
          </svg>
        </button>
      </header>

      <div className="ns-scroll">
        <nav className="ns-group" aria-label="工作台">
          <button
            type="button"
            className={`ns-nav-item${
              workspace === "brief" && selectionKind === "today" ? " active" : ""
            }`}
            onClick={onSelectToday}
          >
            <svg
              className="ns-nav-icon"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.7"
              strokeLinecap="round"
              strokeLinejoin="round"
            >
              <circle cx="12" cy="12" r="4" />
              <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41" />
            </svg>
            <span className="ns-nav-label">今日总览</span>
          </button>

          <button
            type="button"
            className={`ns-nav-item${workspace === "items" ? " active" : ""}`}
            onClick={() => onWorkspaceChange("items")}
          >
            <svg
              className="ns-nav-icon"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.7"
              strokeLinecap="round"
              strokeLinejoin="round"
            >
              <path d="M12 3 3 8l9 5 9-5-9-5Z" />
              <path d="m3 12 9 5 9-5" />
              <path d="m3 16 9 5 9-5" />
            </svg>
            <span className="ns-nav-label">情报库</span>
          </button>

          <button
            type="button"
            className={`ns-nav-item${workspace === "schedule" ? " active" : ""}`}
            onClick={() => onWorkspaceChange("schedule")}
          >
            <svg
              className="ns-nav-icon"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              strokeWidth="1.7"
              strokeLinecap="round"
              strokeLinejoin="round"
            >
              <rect x="3" y="5" width="18" height="16" rx="2" />
              <path d="M8 3v4M16 3v4M3 10h18" />
              <path d="M12 13v3l2 1" />
            </svg>
            <span className="ns-nav-label">调度与日志</span>
          </button>
        </nav>

        <div className="ns-section">
          <div className="ns-section-head">
            <span>关注任务</span>
            <div className="ns-add-wrap">
              <button
                type="button"
                className="ns-section-add"
                title="新建监控任务"
                aria-label="新建监控任务"
                aria-expanded={addMenu === "task"}
                onClick={() =>
                  setAddMenu((value) => (value === "task" ? null : "task"))
                }
              >
                <svg
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                >
                  <path d="M12 5v14M5 12h14" />
                </svg>
              </button>
              {addMenu === "task" ? (
                <>
                  <div
                    className="ns-add-mask"
                    role="presentation"
                    onClick={() => setAddMenu(null)}
                  />
                  <div className="ns-add-menu" role="menu">
                    <button
                      type="button"
                      role="menuitem"
                      onClick={() => {
                        setAddMenu(null);
                        onNewTaskInChat();
                      }}
                    >
                      <svg
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="1.7"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      >
                        <path d="M21 11.5a8.4 8.4 0 0 1-8.5 8.5H4l2-3.6A8.5 8.5 0 1 1 21 11.5Z" />
                      </svg>
                      <span>在对话中展开</span>
                    </button>
                    <button
                      type="button"
                      role="menuitem"
                      onClick={() => {
                        setAddMenu(null);
                        onManualCreateTask();
                      }}
                    >
                      <svg
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="1.7"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      >
                        <path d="M12 20h9" />
                        <path d="M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4Z" />
                      </svg>
                      <span>手动添加任务</span>
                    </button>
                  </div>
                </>
              ) : null}
            </div>
          </div>
          {tasks.length === 0 ? (
            <p className="ns-empty">在右侧对话里告诉我你关注什么</p>
          ) : (
            <div className="ns-list">
              {tasks.map((task) => {
                const active =
                  workspace === "brief" &&
                  selectionKind === "task" &&
                  selectedTaskId === task.id;
                const isRunning = runningTaskIds.includes(task.id);
                const sources = task.sources
                  .map((source) => SOURCE_LABEL[source] ?? source)
                  .join(" / ");
                return (
                  <div
                    key={task.id}
                    role="button"
                    tabIndex={0}
                    className={`ns-item${active ? " active" : ""}${
                      task.status === "paused" ? " paused" : ""
                    }`}
                    onClick={() => onSelectTask(task)}
                    onKeyDown={(event) => {
                      if (event.key === "Enter" || event.key === " ") {
                        event.preventDefault();
                        onSelectTask(task);
                      }
                    }}
                  >
                    <div className="ns-item-top">
                      <span
                        className={`ns-dot${
                          isRunning ? " running" : task.status === "active" ? " on" : ""
                        }`}
                        aria-hidden="true"
                      />
                      <span className="ns-item-name" title={task.name}>
                        {task.name}
                      </span>
                      <button
                        type="button"
                        className="ns-item-action"
                        title="把任务加入对话"
                        onClick={(event) => {
                          event.stopPropagation();
                          onAddTaskContext(task);
                        }}
                      >
                        + 对话
                      </button>
                    </div>
                    <div className="ns-item-sub">
                      {isRunning ? "执行中 · " : task.status === "paused" ? "已暂停 · " : ""}
                      {taskFreqText(task)}
                      {sources ? ` · ${sources}` : ""}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </div>

        <div className="ns-section">
          <div className="ns-section-head">
            <span>时刻表清单</span>
            <div className="ns-add-wrap">
              <button
                type="button"
                className="ns-section-add"
                title="新建时刻表清单"
                aria-label="新建时刻表清单"
                aria-expanded={addMenu === "watchlist"}
                onClick={() =>
                  setAddMenu((value) => (value === "watchlist" ? null : "watchlist"))
                }
              >
                <svg
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                >
                  <path d="M12 5v14M5 12h14" />
                </svg>
              </button>
              {addMenu === "watchlist" ? (
                <>
                  <div
                    className="ns-add-mask"
                    role="presentation"
                    onClick={() => setAddMenu(null)}
                  />
                  <div className="ns-add-menu" role="menu">
                    <button
                      type="button"
                      role="menuitem"
                      onClick={() => {
                        setAddMenu(null);
                        onNewWatchlistInChat();
                      }}
                    >
                      <svg
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="1.7"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      >
                        <path d="M21 11.5a8.4 8.4 0 0 1-8.5 8.5H4l2-3.6A8.5 8.5 0 1 1 21 11.5Z" />
                      </svg>
                      <span>在对话中展开</span>
                    </button>
                    <button
                      type="button"
                      role="menuitem"
                      onClick={() => {
                        setAddMenu(null);
                        onOpenWatchlistImport();
                      }}
                    >
                      <svg
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="1.7"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      >
                        <path d="M12 16V4m0 0L7 9m5-5 5 5" />
                        <path d="M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3" />
                      </svg>
                      <span>手动添加清单</span>
                    </button>
                  </div>
                </>
              ) : null}
            </div>
          </div>
          {watchlists.length === 0 ? (
            <p className="ns-empty">还没有清单，点 + 新建</p>
          ) : (
            <div className="ns-list">
              {watchlists.map((wl) => {
                const active = workspace === "watchlist" && selectedWatchlistId === wl.id;
                return (
                  <button
                    type="button"
                    key={wl.id}
                    className={`ns-item${active ? " active" : ""}${
                      wl.status === "paused" ? " paused" : ""
                    }`}
                    onClick={() => onSelectWatchlist(wl.id)}
                  >
                    <div className="ns-item-top">
                      <svg
                        className="ns-item-icon"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        strokeWidth="1.7"
                        strokeLinecap="round"
                        strokeLinejoin="round"
                      >
                        <path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01" />
                      </svg>
                      <span className="ns-item-name" title={wl.name}>
                        {wl.name}
                      </span>
                      <span className="ns-item-count">{wl.itemCount}</span>
                    </div>
                    <div className="ns-item-sub">
                      {wl.status === "paused" ? "已暂停 · " : ""}
                      重点关注 {wl.focusCount} · 共 {wl.itemCount} 项
                    </div>
                  </button>
                );
              })}
            </div>
          )}
        </div>
      </div>

      <footer className="ns-foot">
        <button
          type="button"
          className={`ns-nav-item${workspace === "memory" ? " active" : ""}`}
          onClick={() => onWorkspaceChange("memory")}
        >
          <svg
            className="ns-nav-icon"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.7"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3z" />
            <path d="M5 19h14" />
          </svg>
          <span className="ns-nav-label">个人画像与记忆</span>
        </button>

        <button
          type="button"
          className={`ns-nav-item${workspace === "settings" ? " active" : ""}`}
          onClick={() => onWorkspaceChange("settings")}
        >
          <svg
            className="ns-nav-icon"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.7"
            strokeLinecap="round"
            strokeLinejoin="round"
          >
            <circle cx="12" cy="12" r="3" />
            <path d="M19 12a7 7 0 0 0-.1-1l2-1.5-2-3.5-2.4 1a7 7 0 0 0-1.7-1L14.5 3h-4l-.4 2.6a7 7 0 0 0-1.7 1L6 5.6l-2 3.5L6.1 11a7 7 0 0 0 0 2L4 14.5l2 3.5 2.4-1a7 7 0 0 0 1.7 1l.4 2.6h4l.4-2.6a7 7 0 0 0 1.7-1l2.4 1 2-3.5-2-1.5c.1-.3.1-.7.1-1Z" />
          </svg>
          <span className="ns-nav-label">设置</span>
        </button>
      </footer>
    </aside>
  );
}
