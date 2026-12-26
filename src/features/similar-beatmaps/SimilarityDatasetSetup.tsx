import { useState } from "react";
import { Check, Database, Download, ExternalLink, File, Folder, FolderOpen, RefreshCw } from "lucide-react";

import { PageHeader } from "../../shared/components/PageHeader";
import { Badge, Button, EmptyState } from "../../shared/components/ui";
import { desktopApi } from "../../shared/lib/tauri";
import type { SimilarityIndexStatus } from "../../shared/types/osu";
import { similarityIndexRecovery } from "./viewModel";
import "./similarityDatasetSetup.css";

const releases = "https://github.com/osuplusplus/osu-difficulty-lab/releases";
const releaseTag = "v0.3.0";
const datasets = {
  osu: {
    mode: "osu!standard",
    archive: "osu-difficulty-lab-dataset-v0.3.0.zip",
    size: "98.2 MiB",
    database: "metadata.sqlite",
    features: "features-v1.bin",
  },
  mania: {
    mode: "osu!mania",
    archive: "osu-mania-dataset-1.0.zip",
    size: "31.8 MiB",
    database: "mania-metadata.sqlite",
    features: "mania-features-v1.bin",
  },
};

function DirectoryExample({ dataset }: { dataset: (typeof datasets)[keyof typeof datasets] }) {
  return (
    <figure className="dataset-example">
      <figcaption>解压后的目录示例</figcaption>
      <div className="dataset-root">
        <FolderOpen size={18} />选择这一层<Check size={16} />
        <code>{dataset.archive.replace(/\.zip$/, "")}</code>
      </div>
      <ul>
        <li><Folder size={16} />indexes</li>
        <li><Folder size={16} />normalizers</li>
        <li><Database size={16} />{dataset.database}</li>
        <li><File size={16} />{dataset.features}</li>
      </ul>
      <p>如果解压后有多层同名文件夹，请逐层打开，选中能同时看到以上内容的那一层。</p>
    </figure>
  );
}

interface SetupProps {
  status: SimilarityIndexStatus;
  busy: boolean;
  notice: string | null;
  onChoose: () => void;
  onRetry: () => void;
}

export function SimilarityDatasetSetup({ status, busy, notice, onChoose, onRetry }: SetupProps) {
  const [failedUrl, setFailedUrl] = useState<string | null>(null);
  const { ruleset, state } = status;
  if (state === "ready") return null;
  if (state === "unsupported" || (ruleset !== "osu" && ruleset !== "mania")) {
    return <EmptyState title="当前模式暂不支持相似谱面" description="请切换到 osu!standard 或 osu!mania 后再使用相似谱面。" />;
  }

  const dataset = datasets[ruleset];
  const downloadUrl = `${releases}/download/${releaseTag}/${dataset.archive}`;
  async function openLink(url: string) {
    setFailedUrl(null);
    try {
      await desktopApi.openExternal(url);
    } catch {
      setFailedUrl(url);
    }
  }

  return (
    <div className="dataset-setup">
      <PageHeader title="相似谱面" actions={<Badge tone="cyan" className="normal-case">{dataset.mode}</Badge>} />
      <div className="dataset-guide">
        <h2>配置相似谱面数据集</h2>
        <p>OPP 在本机匹配相似谱面，Standard 和 Mania 需分别配置。已解压数据集可直接跳到第 3 步。</p>
        {state !== "unconfigured" && (
          <div role="alert" className="dataset-warning">
            <strong>{similarityIndexRecovery[state]}</strong>
            {status.directory && <div>{status.directory}</div>}
            {status.message && <div>{status.message}</div>}
          </div>
        )}
        <div className="dataset-columns">
          <ol className="dataset-steps">
            <li>
              <h3>下载 {dataset.mode} 数据集</h3>
              <p>用浏览器下载下方 ZIP 压缩包。如果下载没有开始，请打开 GitHub 发布页，在 Assets 下点击同名文件。</p>
              <div className="dataset-archive"><code>{dataset.archive}</code> · {dataset.size}</div>
              <div className="dataset-actions">
                <Button type="button" variant="primary" onClick={() => void openLink(downloadUrl)}>
                  <Download size={16} />下载数据集
                </Button>
                <Button type="button" variant="ghost" onClick={() => void openLink(`${releases}/tag/${releaseTag}`)}>
                  GitHub 发布页<ExternalLink size={14} />
                </Button>
              </div>
              {failedUrl && <div className="dataset-warning" role="alert">无法打开浏览器，请复制链接手动打开。<div className="select-all">{failedUrl}</div></div>}
            </li>
            <li>
              <h3>完整解压到固定位置</h3>
              <p>右键点击 ZIP，选择“全部解压”或“解压到”。请保留所有文件和子目录，解压后不要移动或删除该文件夹。</p>
            </li>
            <li>
              <h3>选择数据集目录</h3>
              <p>选择直接包含 <code>{dataset.database}</code> 的文件夹，不要选 <code>indexes</code> 子目录。OPP 会记住路径，校验通过后自动打开搜索页。</p>
              <div className="dataset-actions">
                <Button type="button" variant={state === "unconfigured" ? "secondary" : "primary"} onClick={onChoose} disabled={busy}>
                  <FolderOpen size={16} />选择数据集目录
                </Button>
                {(status.directory || notice) && (
                  <Button type="button" variant="ghost" onClick={onRetry} disabled={busy}>
                    <RefreshCw size={15} />重新校验
                  </Button>
                )}
                {busy && <span role="status">正在校验…</span>}
              </div>
              {notice && <div role="alert" className="dataset-warning">{notice}</div>}
            </li>
          </ol>
          <DirectoryExample dataset={dataset} />
        </div>
      </div>
    </div>
  );
}
