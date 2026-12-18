import { describe, expect, it } from "vitest";

import {
  decodeBase64Bytes,
  derivePublicBase64,
  extractClientPublicKey,
  loadSeedKey,
  signBytes,
  verifyBytes,
} from "./sign-update-manifest.mjs";

// 与 src-tauri/src/features/update.rs 单测相同的测试密钥材料（种子字节 1..=32）。
const TEST_SEED_B64 = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=";
const TEST_PUBLIC_B64 = "ebVWLo/mVPlAeLES6KmLp5AfhTrmlb7X4OORC60ElmQ=";
const TEST_MANIFEST =
  '{"version":"1.2.3","url":"https://github.com/osuplusplus/OPP/releases/download/v1.2.3/OPP_1.2.3_windows_x64_portable.exe","sha256":"' +
  "a".repeat(64) +
  '"}';

describe("sign-update-manifest", () => {
  it("derives the public key from the seed", () => {
    expect(derivePublicBase64(loadSeedKey(TEST_SEED_B64))).toBe(TEST_PUBLIC_B64);
  });

  it("signs and verifies manifest bytes", () => {
    const signature = signBytes(Buffer.from(TEST_MANIFEST, "utf8"), TEST_SEED_B64);
    expect(
      verifyBytes(Buffer.from(TEST_MANIFEST, "utf8"), signature, TEST_PUBLIC_B64),
    ).toBe(true);
  });

  it("rejects tampered manifest bytes", () => {
    const signature = signBytes(Buffer.from(TEST_MANIFEST, "utf8"), TEST_SEED_B64);
    const tampered = TEST_MANIFEST.replace('"1.2.3"', '"9.9.9"');
    expect(
      verifyBytes(Buffer.from(tampered, "utf8"), signature, TEST_PUBLIC_B64),
    ).toBe(false);
  });

  it("rejects signatures from another key", () => {
    const otherSeed = Buffer.alloc(32, 7).toString("base64");
    const signature = signBytes(Buffer.from(TEST_MANIFEST, "utf8"), otherSeed);
    expect(
      verifyBytes(Buffer.from(TEST_MANIFEST, "utf8"), signature, TEST_PUBLIC_B64),
    ).toBe(false);
  });

  it("rejects malformed base64 inputs", () => {
    expect(() => decodeBase64Bytes("not-base64!!", 32, "Seed")).toThrow();
    expect(() => decodeBase64Bytes("AAAA", 32, "Seed")).toThrow();
    expect(() => loadSeedKey("AAAA")).toThrow();
  });

  it("extracts the configured client trust root", () => {
    const source = `const X = 1;\nconst RELEASE_MANIFEST_PUBLIC_KEY: &str = "${TEST_PUBLIC_B64}";\n`;
    expect(extractClientPublicKey(source)).toBe(TEST_PUBLIC_B64);
  });

  it("refuses an unconfigured or missing client trust root", () => {
    expect(() =>
      extractClientPublicKey('const RELEASE_MANIFEST_PUBLIC_KEY: &str = "";'),
    ).toThrow(/not configured/);
    expect(() => extractClientPublicKey("no const here")).toThrow(
      /Could not find/,
    );
  });
});
