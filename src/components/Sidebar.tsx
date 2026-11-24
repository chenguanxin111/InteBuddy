import type { TaskRow, Watchlist, Workspace } from "../types";
import { SOURCE_LABEL, taskFreqText } from "../types";

type Props = {
  workspace: Workspace;
  selectionKind: "today" | "task" | "watchlist";
  selectedTaskId: number | null;
  selectedWatchlistId: number | null;
  tasks: TaskRow[];
  watchlists: Watchlist[];
  taskbarOpen: boolean;
  onWorkspaceChange: (workspace: Workspace) => void;
  onToggleTaskbar: () => void;
  onSelectToday: () => void;
  onSelectTask: (task: TaskRow) => void;
  onAddTaskContext: (task: TaskRow) => void;
  onSelectWatchlist: (id: number) => void;
  onOpenWatchlistImport: () => void;
};

export default function Sidebar({
  workspace,
  selectionKind,
  selectedTaskId,
  selectedWatchlistId,
  tasks,
  watchlists,
  taskbarOpen,
  onWorkspaceChange,
  onToggleTaskbar,
  onSelectToday,
  onSelectTask,
  onAddTaskContext,
  onSelectWatchlist,
  onOpenWatchlistImport,
}: Props) {
  return (
    <>
      <nav className="rail">
        <div className="rail-logo">IB</div>

        <button
          className={workspace === "brief" ? "rail-btn on" : "rail-btn"}
          title="情报简报"
          aria-label="情报简报"
          onClick={() => onWorkspaceChange("brief")}
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
            <path d="M6 3h9l4 4v14H6z" />
            <path d="M15 3v4h4" />
            <path d="M9 12h6M9 16h5" />
          </svg>
        </button>

        <button
          className={workspace === "items" ? "rail-btn on" : "rail-btn"}
          title="情报库"
          aria-label="情报库"
          onClick={() => onWorkspaceChange("items")}
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
            <path d="M12 3 3 8l9 5 9-5-9-5Z" />
            <path d="m3 12 9 5 9-5" />
            <path d="m3 16 9 5 9-5" />
          </svg>
        </button>

        <div className="rail-spacer" />

        <button
          className={workspace === "memory" ? "rail-btn on" : "rail-btn"}
          title="记忆"
          aria-label="记忆"
          onClick={() => onWorkspaceChange("memory")}
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
            <circle cx="12" cy="12" r="8" />
            <path d="M12 8v4l3 2" />
          </svg>
        </button>

        <button
          className={workspace === "settings" ? "rail-btn on" : "rail-btn"}
          title="设置"
          aria-label="设置"
          onClick={() => onWorkspaceChange("settings")}
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
            <circle cx="12" cy="12" r="3" />
            <path d="M19 12a7 7 0 0 0-.1-1l2-1.5-2-3.5-2.4 1a7 7 0 0 0-1.7-1L14.5 3h-4l-.4 2.6a7 7 0 0 0-1.7 1L6 5.6l-2 3.5L6.1 11a7 7 0 0 0 0 2L4 14.5l2 3.5 2.4-1a7 7 0 0 0 1.7 1l.4 2.6h4l.4-2.6a7 7 0 0 0 1.7-1l2.4 1 2-3.5-2-1.5c.1-.3.1-.7.1-1Z" />
          </svg>
        </button>

        <button
          className="rail-btn"
          title="收起 / 展开任务栏（Ctrl+B）"
          aria-label="收起或展开任务栏"
          onClick={onToggleTaskbar}
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
            {taskbarOpen ? <path d="m14 6-6 6 6 6" /> : <path d="m10 6 6 6-6 6" />}
          </svg>
        </button>
      </nav>

      {taskbarOpen ? (
        <aside className="sidebar">
          <div className="brand">InteBuddy</div>
          <div className="brand-sub">个人情报 Agent</div>

          <div className="group-title">总览</div>
          <button
            className={
              workspace === "brief" && selectionKind === "today"
                ? "overview on"
                : "overview"
            }
            onClick={onSelectToday}
          >
            <span>☀ 今日总览</span>
            <span className="overview-sub">今天所有任务的新简报</span>
          </button>

          <div className="group-title">关注任务</div>
          {tasks.length === 0 ? (
            <p className="hint">还没有任务</p>
          ) : (
            tasks.map((task) => (
              <button
                className={
                  workspace === "brief" &&
                  selectionKind === "task" &&
                  selectedTaskId === task.id
                    ? "task clickable on"
                    : "task clickable"
                }
                key={task.id}
                onClick={() => onSelectTask(task)}
              >
                <div className="task-row">
                  <span className="task-name">{task.name}</span>
                  <span
                    className="task-add"
                    role="button"
                    tabIndex={0}
                    title="把任务加入对话"
                    onClick={(event) => {
                      event.stopPropagation();
                      onAddTaskContext(task);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        event.stopPropagation();
                        onAddTaskContext(task);
                      }
                    }}
                  >
                    ＋对话
                  </span>
                </div>
                <div className="task-meta">
                  {task.status === "paused" ? "已暂停 · " : ""}
                  {taskFreqText(task)} ·{" "}
                  {task.sources.map((source) => SOURCE_LABEL[source] ?? source).join(" / ")}
                </div>
              </button>
            ))
          )}

          <div className="group-title group-title-split">
            <span>时刻表清单</span>
            <button className="group-add" title="导入清单" onClick={onOpenWatchlistImport}>
              ＋
            </button>
          </div>
          {watchlists.length === 0 ? (
            <p className="hint">还没有清单，点 ＋ 导入</p>
          ) : (
            watchlists.map((wl) => (
              <button
                className={
                  workspace === "watchlist" && selectedWatchlistId === wl.id
                    ? "task clickable on"
                    : "task clickable"
                }
                key={wl.id}
                onClick={() => onSelectWatchlist(wl.id)}
              >
                <div className="task-row">
                  <span className="task-name">{wl.name}</span>
                  <span className="wl-count">{wl.itemCount}</span>
                </div>
                <div className="task-meta">
                  {wl.status === "paused" ? "已暂停 · " : ""}
                  P0 {wl.p0Count} / 共 {wl.itemCount} 项
                </div>
              </button>
            ))
          )}
        </aside>
      ) : null}
    </>
  );
}
