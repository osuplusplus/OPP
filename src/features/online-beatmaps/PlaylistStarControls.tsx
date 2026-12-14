import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { FULL_STAR_RANGE } from "./playlistImportModel";

/**
 * 精确值输入。
 *
 * 用 text + draft 而不是 `type="number"`：number 输入框在敲下 `5.` 的瞬间会把它规范化成
 * `5`，小数点被吃掉，输不进 `5.23`。draft 让输入过程保留原始文本，失焦后回显两位小数。
 *
 * 空值不作为 0 提交：清空输入框通常是"想重输"，此时立刻提交 0 会把另一端的边界也压下去。
 */
function StarNumberInput({ label, value, disabled, onChange }: {
  label: string;
  value: number;
  disabled: boolean;
  onChange: (value: number) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  return <input
    className="pl-star-value"
    type="text"
    inputMode="decimal"
    aria-label={label}
    disabled={disabled}
    value={draft ?? value.toFixed(2)}
    onChange={(event) => {
      const raw = event.target.value;
      setDraft(raw);
      if (raw.trim() === "") return;
      const parsed = Number.parseFloat(raw);
      if (Number.isFinite(parsed)) onChange(parsed);
    }}
    onBlur={() => setDraft(null)}
  />;
}

/**
 * 一条星级轨道：步进按钮 + 滑块 + 精确值。
 *
 * 细节都来自原型：滚轮 ±0.01（Shift 加速到 0.1）、长按 ± 连续步进、滑块粗调。
 * 从 0 调到 10 若只靠 0.01 步进太慢，Shift 加速是必需品。
 */
export function StarTrack({ label, value, disabled, onChange }: {
  label: string;
  value: number;
  disabled: boolean;
  onChange: (value: number) => void;
}) {
  const rangeRef = useRef<HTMLInputElement | null>(null);
  const holdRef = useRef<number | null>(null);
  // 用 ref 拿最新回调：wheel 监听只挂一次，避免每次数值变化都重挂。
  // 赋值必须放在 effect 里——渲染期间写 ref 会触发 react-hooks/refs。
  const onChangeRef = useRef(onChange);
  useEffect(() => {
    onChangeRef.current = onChange;
  }, [onChange]);

  useEffect(() => {
    const element = rangeRef.current;
    if (!element) return;
    const handleWheel = (event: WheelEvent) => {
      if (disabled) return;
      // React 的 onWheel 走 passive 监听，preventDefault 会被忽略，所以这里挂原生事件。
      event.preventDefault();
      const current = Number(element.value);
      onChangeRef.current(current + (event.deltaY < 0 ? 1 : -1) * (event.shiftKey ? 0.1 : 0.01));
    };
    element.addEventListener("wheel", handleWheel, { passive: false });
    return () => element.removeEventListener("wheel", handleWheel);
  }, [disabled]);

  const stopHold = () => {
    if (holdRef.current !== null) {
      window.clearInterval(holdRef.current);
      holdRef.current = null;
    }
  };
  useEffect(() => stopHold, []);

  const startHold = (direction: number) => (event: ReactPointerEvent<HTMLButtonElement>) => {
    event.preventDefault();
    if (disabled) return;
    const step = () => {
      const current = Number(rangeRef.current?.value ?? value);
      onChangeRef.current(current + direction * 0.01);
    };
    step();
    holdRef.current = window.setInterval(step, 110);
  };

  return <div className="pl-star-track">
    <span className="pl-star-caption">{label}</span>
    <button
      type="button" className="pl-star-step" disabled={disabled}
      aria-label={`${label}减 0.01`}
      onPointerDown={startHold(-1)} onPointerUp={stopHold}
      onClick={(event) => { if (event.detail === 0) onChange(value - 0.01); }}
      onPointerLeave={stopHold} onPointerCancel={stopHold}
    >−</button>
    <input
      ref={rangeRef} className="pl-star-slider" type="range"
      aria-label={`${label}滑块`}
      min={FULL_STAR_RANGE.min} max={FULL_STAR_RANGE.max} step={0.01}
      value={value} disabled={disabled}
      onChange={(event) => onChange(Number(event.target.value))}
    />
    <button
      type="button" className="pl-star-step" disabled={disabled}
      aria-label={`${label}加 0.01`}
      onPointerDown={startHold(1)} onPointerUp={stopHold}
      onClick={(event) => { if (event.detail === 0) onChange(value + 0.01); }}
      onPointerLeave={stopHold} onPointerCancel={stopHold}
    >+</button>
    <StarNumberInput label={label} value={value} disabled={disabled} onChange={onChange} />
  </div>;
}

/** 星级分布轴：每个难度一个点，落在当前区间内的会点亮。 */
export function DifficultySpread({ stars, min, max }: { stars: number[]; min: number; max: number }) {
  const position = (star: number) => `${Math.min(100, Math.max(0, star * 10))}%`;
  return <div className="pl-spread" aria-hidden="true">
    <div className="pl-spread-track" />
    <div
      className="pl-spread-fill"
      style={{ left: position(min), width: `${Math.max(0, max - min) * 10}%` }}
    />
    <div className="pl-spread-dots">
      {stars.map((star, index) => <i
        key={`${star}-${index}`}
        data-in={(star >= min && star <= max) || undefined}
        style={{ left: position(star) }}
      />)}
    </div>
  </div>;
}
