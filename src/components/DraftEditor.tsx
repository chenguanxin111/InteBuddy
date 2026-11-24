import type { Draft, ProviderMeta } from "../types";
import { splitTerms } from "../types";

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
  providers: ProviderMeta[];
};

export default function DraftEditor({ draft, onChange, providers }: Props) {
  const enabledProviders = providers.filter((provider) => provider.enabled);
  // 已勾选但后来被停用的信源也要显示出来，允许用户取消勾选
  const disabledSelected =
    providers.length > 0
      ? draft.sources.filter(
          (source) => !enabledProviders.some((provider) => provider.id === source)
        )
      : [];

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
        {providers.length === 0 ? (
          <p className="hint">正在读取情报源…</p>
        ) : (
          <div>
            {enabledProviders.map((provider) => (
              <label className="check" key={provider.id}>
                <input
                  type="checkbox"
                  checked={draft.sources.includes(provider.id)}
                  onChange={() => toggleSource(provider.id)}
                />
                {provider.name}
              </label>
            ))}
            {disabledSelected.map((source) => {
              const provider = providers.find((item) => item.id === source);
              return (
                <label className="check off" key={source}>
                  <input
                    type="checkbox"
                    checked
                    onChange={() => toggleSource(source)}
                  />
                  {provider?.name ?? source}
                  <span className="tag">已停用</span>
                </label>
              );
            })}
            {enabledProviders.length === 0 ? (
              <p className="hint">
                还没有启用的情报源，请到「设置 → 情报源中心」启用。
              </p>
            ) : null}
          </div>
        )}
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
