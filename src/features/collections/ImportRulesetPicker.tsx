import { Check } from "lucide-react";

import { RulesetIcon } from "../../shared/components/RulesetIcon";
import { rulesetLabels } from "../../shared/lib/format";
import type { Ruleset } from "../../shared/types/osu";
import { ALL_IMPORT_RULESETS } from "./importRuleset";
import "./ImportRulesetPicker.css";

/**
 * 导入 / 补齐流程共用的模式多选分段控件。
 *
 * 与上游 `ModeSwitch` 统一使用 `RulesetIcon` 与 `.opp-action` 交互基线；
 * 选中态同时展示主题色边框/底色与勾选图标，在深浅主题和任意容器内均清晰可辨。
 * 空选择由调用方禁用主按钮并提示。
 */
export function ImportRulesetPicker({ value, onChange }: { value: readonly Ruleset[]; onChange: (next: Ruleset[]) => void }) {
  return (
    <div aria-label="导入模式范围" className="import-ruleset-picker" role="group">
      {ALL_IMPORT_RULESETS.map((ruleset) => {
        const active = value.includes(ruleset);
        return (
          <button
            aria-pressed={active}
            className="opp-action import-ruleset-chip"
            data-active={active || undefined}
            key={ruleset}
            onClick={() => onChange(active ? value.filter((item) => item !== ruleset) : [...value, ruleset])}
            type="button"
          >
            <RulesetIcon className="import-ruleset-icon" mode={ruleset} />
            <span>{rulesetLabels[ruleset]}</span>
            {active ? <Check aria-hidden="true" className="import-ruleset-check" strokeWidth={2.6} /> : null}
          </button>
        );
      })}
    </div>
  );
}
