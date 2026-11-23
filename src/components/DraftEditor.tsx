import type { Draft } from "../types";
import { ALL_SOURCES, SOURCE_LABEL, splitTerms } from "../types";

const WEEKDAYS = [
  { value: 1, label: "周一" },
  { value: 2, label: "周二" },
  { value: 3, label: "周三" },
  { value: 4, label: "周四" },
  { value: 5, label: "周五" },
  { value: 6, label: "周六" },
  { value: 7, label: "周日" },
];

type Props = {
  draft: Draft;
  onChange: (patch: Partial<Draft>) => void;
};

export default function DraftEditor({ draft, onChange }: Props) {
  function toggleSource(source: string) {
    const next = draft.sources.includes(source)
      ? draft.sources.filter((item) => item !== source)
      : [...draft.sources, source];
    onChange({ sources: next });
  }

  function toggleDay(day: number) {
    const current = draft.freqDays ?? [];
    const next = current.includes(day)
      ? current.filter((value) => value !== day)
      : [...current, day].sort((a, b) => a - b);
    onChange({ freqDays: next });
  }

  return (
    <>
      <label>
        任务名称
        <input value={draft.name} onChange={(e) => onChange({ name: e.currentTarget.value })} />
      </label>

      <div className="field">
        <span className="label">主题</span>
        <div>
          {draft.topics.map((topic) => (
            <span className="chip" key={topic}>
              {topic}
            </span>
          ))}
        </div>
      </div>

      <label>
        检索词（逗号分隔）
        <input
          value={draft.keywords.join("、")}
          onChange={(e) => onChange({ keywords: splitTerms(e.currentTarget.value) })}
        />
      </label>

      <label>
        屏蔽词（逗号分隔，可留空）
        <input
          value={draft.blocks.join("、")}
          onChange={(e) => onChange({ blocks: splitTerms(e.currentTarget.value) })}
        />
      </label>

      <div className="field">
        <span className="label">频率</span>
        <div className="inline">
          <select
            value={draft.freq.type}
            onChange={(e) => onChange({ freq: { ...draft.freq, type: e.currentTarget.value } })}
          >
            <option value="manual">手动</option>
            <option value="daily">每日</option>
            <option value="weekly">每周</option>
          </select>
          <input
            type="time"
            value={draft.freq.time}
            disabled={draft.freq.type === "manual"}
            onChange={(e) => onChange({ freq: { ...draft.freq, time: e.currentTarget.value } })}
          />
        </div>
        {draft.freq.type === "weekly" ? (
          <div className="weekdays">
            {WEEKDAYS.map((day) => (
              <label className="check" key={day.value}>
                <input
                  type="checkbox"
                  checked={(draft.freqDays ?? []).includes(day.value)}
                  onChange={() => toggleDay(day.value)}
                />
                {day.label}
              </label>
            ))}
          </div>
        ) : null}
      </div>

      <div className="field">
        <span className="label">信源</span>
        <div>
          {ALL_SOURCES.map((source) => (
            <label className="check" key={source}>
              <input
                type="checkbox"
                checked={draft.sources.includes(source)}
                onChange={() => toggleSource(source)}
              />
              {SOURCE_LABEL[source]}
            </label>
          ))}
        </div>
      </div>

      <div className="field inline">
        <label>
          时间窗（天）
          <input
            type="number"
            min={1}
            max={90}
            value={draft.timeWindowDays}
            onChange={(e) =>
              onChange({ timeWindowDays: Number(e.currentTarget.value) || 7 })
            }
          />
        </label>
        <label>
          每源条数
          <input
            type="number"
            min={5}
            max={50}
            value={draft.maxPerSource}
            onChange={(e) =>
              onChange({ maxPerSource: Number(e.currentTarget.value) || 20 })
            }
          />
        </label>
      </div>
    </>
  );
}
