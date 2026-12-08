import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

const SCRIPT_PATH = join(
	dirname(fileURLToPath(import.meta.url)),
	"../../scripts/pnpm-audit-to-sarif.cjs",
);

let tmpDir: string;
const run = (input: string) => {
	const inputPath = join(tmpDir, "audit.json");
	const outputPath = join(tmpDir, "out.sarif");
	writeFileSync(inputPath, input);
	const res = spawnSync("node", [SCRIPT_PATH, inputPath, outputPath], {
		encoding: "utf-8",
	});
	return { res, outputPath };
};

beforeEach(() => {
	tmpDir = mkdtempSync(join(tmpdir(), "pnpm-audit-sarif-"));
});

afterEach(() => {
	rmSync(tmpDir, { recursive: true, force: true });
});

describe("pnpm-audit-to-sarif", () => {
	it("maps each advisory to a SARIF result with severity level", () => {
		const { res, outputPath } = run(
			JSON.stringify({
				advisories: {
					"1": {
						id: 1,
						github_advisory_id: "GHSA-mrhx-c7xc-m3w5",
						module_name: "zod",
						severity: "high",
						title: "Zod can exhaust memory",
						url: "https://github.com/advisories/GHSA-mrhx-c7xc-m3w5",
						vulnerable_versions: "<4.6.6",
						patched_versions: ">=4.6.6",
					},
					"2": {
						id: 2,
						module_name: "glob",
						severity: "low",
						title: "minor",
						vulnerable_versions: "<10",
						patched_versions: ">=10",
					},
				},
			}),
		);
		expect(res.status).toBe(0);
		const sarif = JSON.parse(readFileSync(outputPath, "utf-8"));
		const results = sarif.runs[0].results;
		expect(results.map((r: { ruleId: string }) => r.ruleId)).toEqual([
			"GHSA-mrhx-c7xc-m3w5",
			"2",
		]);
		expect(results.map((r: { level: string }) => r.level)).toEqual([
			"error",
			"note",
		]);
		expect(sarif.runs[0].tool.driver.rules).toHaveLength(2);
	});

	it("writes an empty result list when there are no advisories", () => {
		const { res, outputPath } = run(JSON.stringify({ advisories: {} }));
		expect(res.status).toBe(0);
		expect(
			JSON.parse(readFileSync(outputPath, "utf-8")).runs[0].results,
		).toEqual([]);
	});

	it("fails instead of writing an empty report for non-pnpm input", () => {
		const { res } = run(JSON.stringify({ error: { code: "ENOTFOUND" } }));
		expect(res.status).not.toBe(0);
		expect(res.stderr).toContain("not pnpm audit JSON");
	});
});
