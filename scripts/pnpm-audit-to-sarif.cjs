#!/usr/bin/env node

/**
 * Convert `pnpm audit --json` output to SARIF 2.1.0 for Sonar.
 *
 * Usage:
 *   node pnpm-audit-to-sarif.cjs <pnpm-audit.json> <output.sarif>
 */

const fs = require("node:fs");

const LEVELS = {
	critical: "error",
	high: "error",
	moderate: "warning",
	low: "note",
	info: "note",
};

function toSarif(audit) {
	if (!audit || typeof audit.advisories !== "object") {
		throw new Error("input is not pnpm audit JSON (no advisories object)");
	}
	const advisories = Object.values(audit.advisories);
	const ruleId = (a) => a.github_advisory_id || String(a.id);
	return {
		$schema: "https://json.schemastore.org/sarif-2.1.0.json",
		version: "2.1.0",
		runs: [
			{
				tool: {
					driver: {
						name: "pnpm audit",
						informationUri: "https://pnpm.io/cli/audit",
						rules: advisories.map((a) => ({
							id: ruleId(a),
							shortDescription: { text: a.title },
							helpUri: a.url,
							properties: { severity: a.severity },
						})),
					},
				},
				results: advisories.map((a) => ({
					ruleId: ruleId(a),
					level: LEVELS[a.severity] || "warning",
					message: {
						text: `${a.module_name} ${a.vulnerable_versions}: ${a.title} (fixed in ${a.patched_versions})`,
					},
					locations: [
						{
							physicalLocation: { artifactLocation: { uri: "pnpm-lock.yaml" } },
						},
					],
				})),
			},
		],
	};
}

if (require.main === module) {
	const [input, output] = process.argv.slice(2);
	if (!input || !output) {
		console.error(
			"Usage: node pnpm-audit-to-sarif.cjs <pnpm-audit.json> <output.sarif>",
		);
		process.exit(1);
	}
	const sarif = toSarif(JSON.parse(fs.readFileSync(input, "utf-8")));
	fs.writeFileSync(output, `${JSON.stringify(sarif, null, 2)}\n`);
	console.log(`Wrote ${sarif.runs[0].results.length} result(s) to ${output}`);
}
