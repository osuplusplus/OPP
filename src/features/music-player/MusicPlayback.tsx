import { useRef, useState, type CSSProperties } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Music2 } from "lucide-react";
import { useOppReducedMotion } from "../../shared/lib/motionPreference";
import { musicApi, musicError, musicTime, useMusicState } from "./api";

export function MusicCover({ source }: { source: string | null }) {
  const reduced = useOppReducedMotion();
  return (
    <div className="music-cover" aria-hidden="true">
      <AnimatePresence initial={false}>
        <motion.span
          className="music-cover-layer"
          key={source ?? "placeholder"}
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: reduced ? 0 : .16 }}
        >
          {source ? <img src={source} alt="" draggable={false} /> : <Music2 />}
        </motion.span>
      </AnimatePresence>
    </div>
  );
}

type MusicSliderProps = {
  label: string;
  className?: string;
  value: number;
  max: number;
  step: number;
  disabled?: boolean;
  format: (value: number) => string;
  onCommit: (value: number) => Promise<unknown>;
  onError: (message: string) => void;
  times?: boolean;
};

export function MusicSlider({ label, className = "music-slider", value, max, step, disabled, format, onCommit, onError, times }: MusicSliderProps) {
  const [draft, setDraft] = useState<number | null>(null);
  const pointer = useRef<number | null>(null);
  const commitId = useRef(0);
  const shown = Math.min(max, Math.max(0, draft ?? value));
  const commit = (next: number) => {
    const id = ++commitId.current;
    setDraft(next);
    void onCommit(next).catch((error) => {
      if (id === commitId.current) onError(musicError(error));
    }).finally(() => {
      if (id === commitId.current && pointer.current === null) setDraft(null);
    });
  };
  const cancel = () => {
    if (pointer.current === null) return;
    pointer.current = null;
    setDraft(null);
  };
  return (
    <>
      {times && <span aria-hidden="true">{format(shown)}</span>}
      <input
        aria-label={label}
        aria-valuetext={format(shown)}
        className={className}
        type="range"
        min={0}
        max={max}
        step={step}
        value={shown}
        style={{ "--music-fill": `${shown / max * 100}%` } as CSSProperties}
        disabled={disabled}
        onPointerDown={(event) => {
          if (!event.isPrimary || event.button !== 0) return;
          pointer.current = event.pointerId;
        }}
        onChange={(event) => {
          const next = Number(event.currentTarget.value);
          if (pointer.current === null) commit(next);
          else setDraft(next);
        }}
        onPointerUp={(event) => {
          if (pointer.current !== event.pointerId || pointer.current === null) return;
          pointer.current = null;
          commit(Number(event.currentTarget.value));
        }}
        onPointerCancel={cancel}
        onLostPointerCapture={cancel}
      />
      {times && <span aria-hidden="true">{disabled ? musicTime(0) : format(max)}</span>}
    </>
  );
}

export function MusicProgress({ onError }: { onError: (message: string) => void }) {
  const state = useMusicState();
  return (
    <div className="music-progress">
      <MusicSlider
        key={state.current?.id}
        label="音乐播放进度"
        value={state.position}
        max={state.duration || 1}
        step={.1}
        disabled={!state.duration}
        format={musicTime}
        onCommit={(seconds) => musicApi.control({ action: "seek", seconds })}
        onError={onError}
        times
      />
    </div>
  );
}
