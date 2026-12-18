import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import {
  createPrivateKey,
  createPublicKey,
  sign as cryptoSign,
  verify as cryptoVerify,
} from "node:crypto";

// 为更新清单生成 Ed25519 分离签名：
//   RELEASE_MANIFEST_SIGNING_KEY  必需（环境变量），Base64 编码的 32 字节 Ed25519 种子
//                                 （生产私钥，仅存于 Actions secrets）
//   --client-key <路径>           必需，指向客户端源文件（src-tauri/src/features/update.rs），
//                                 从中提取内置公钥并与签名密钥比对，保证发布渠道与
//                                 客户端信任根绑定：未配置或错配都拒绝签名。
// 用法：
//   node scripts/sign-update-manifest.mjs <manifest 路径> <签名输出路径> --client-key src-tauri/src/features/update.rs
//   node scripts/sign-update-manifest.mjs --check-keys --client-key src-tauri/src/features/update.rs
// 客户端（src-tauri/src/features/update.rs 的 RELEASE_MANIFEST_PUBLIC_KEY）验证通过才接受清单。

// RFC 8410：Ed25519 种子封装为 PKCS#8 DER 的固定前缀。
const PKCS8_ED25519_PREFIX = Buffer.from(
  "302e020100300506032b657004220420",
  "hex",
);

export function decodeBase64Bytes(value, expectedLength, label) {
  const raw = Buffer.from(value, "base64");
  if (raw.length !== expectedLength) {
    throw new Error(`${label} must decode to ${expectedLength} bytes.`);
  }
  return raw;
}

export function loadSeedKey(seedBase64) {
  const seed = decodeBase64Bytes(seedBase64.trim(), 32, "Signing key seed");
  return createPrivateKey({
    key: Buffer.concat([PKCS8_ED25519_PREFIX, seed]),
    format: "der",
    type: "pkcs8",
  });
}

export function derivePublicBase64(seedKey) {
  const spki = createPublicKey(seedKey).export({ format: "der", type: "spki" });
  return spki.subarray(spki.length - 32).toString("base64");
}

export function signBytes(bytes, seedBase64) {
  return cryptoSign(null, bytes, loadSeedKey(seedBase64)).toString("base64");
}

export function verifyBytes(bytes, signatureBase64, publicBase64) {
  const signature = decodeBase64Bytes(signatureBase64.trim(), 64, "Signature");
  const spkiPrefix = Buffer.from("302a300506032b6570032100", "hex");
  const publicKey = createPublicKey({
    key: Buffer.concat([
      spkiPrefix,
      decodeBase64Bytes(publicBase64.trim(), 32, "Public key"),
    ]),
    format: "der",
    type: "spki",
  });
  return cryptoVerify(null, bytes, publicKey, signature);
}

// 从客户端源码中提取内置的受信公钥；未配置（空字符串）视为部署未完成。
export function extractClientPublicKey(source) {
  const match = source.match(
    /RELEASE_MANIFEST_PUBLIC_KEY:\s*&str\s*=\s*"([^"]*)"/,
  );
  if (!match) {
    throw new Error(
      "Could not find RELEASE_MANIFEST_PUBLIC_KEY in the client source.",
    );
  }
  const value = match[1].trim();
  if (!value) {
    throw new Error(
      "Client trust root (RELEASE_MANIFEST_PUBLIC_KEY in src-tauri/src/features/update.rs) is not configured; refusing to sign updates no client can verify.",
    );
  }
  return value;
}

function parseArguments(args) {
  const clientKeyIndex = args.indexOf("--client-key");
  const clientKeyPath =
    clientKeyIndex >= 0 ? args[clientKeyIndex + 1] : undefined;
  const positional = args.filter(
    (value, index) =>
      index !== clientKeyIndex &&
      index !== clientKeyIndex + 1 &&
      value !== "--client-key",
  );
  return { clientKeyPath, positional };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { clientKeyPath, positional } = parseArguments(process.argv.slice(2));
  try {
    if (!clientKeyPath) {
      console.error(
        "Usage: node scripts/sign-update-manifest.mjs <manifest> <signature output> --client-key src-tauri/src/features/update.rs",
      );
      console.error(
        "       node scripts/sign-update-manifest.mjs --check-keys --client-key src-tauri/src/features/update.rs",
      );
      process.exit(1);
    }
    // 签名密钥必须与客户端源码中内置的受信公钥配对，这是发布渠道
    // 与客户端信任根之间唯一的绑定检查；错配即拒绝，避免发布不可验证的更新。
    const seed = (process.env.RELEASE_MANIFEST_SIGNING_KEY ?? "").trim();
    if (!seed) {
      throw new Error(
        "RELEASE_MANIFEST_SIGNING_KEY secret is missing; refusing to build a release without signed update manifests.",
      );
    }
    const derived = derivePublicBase64(loadSeedKey(seed));
    const clientPublic = extractClientPublicKey(readFileSync(clientKeyPath, "utf8"));
    if (derived !== clientPublic) {
      throw new Error(
        "Signing key does not match the public key embedded in the client source; refusing to publish updates no shipped client can verify.",
      );
    }
    if (positional[0] === "--check-keys") {
      console.log(`Update signing keypair verified (public key: ${derived}).`);
    } else {
      const [manifestPath, signaturePath] = positional;
      if (!manifestPath || !signaturePath) {
        console.error(
          "Usage: node scripts/sign-update-manifest.mjs <manifest> <signature output> --client-key src-tauri/src/features/update.rs",
        );
        process.exit(1);
      }
      const signature = signBytes(readFileSync(manifestPath), seed);
      writeFileSync(signaturePath, signature);
      console.log(`Signed ${manifestPath} (public key: ${derived}).`);
    }
  } catch (error) {
    console.error(`Manifest signing failed: ${error.message}`);
    process.exit(1);
  }
}
