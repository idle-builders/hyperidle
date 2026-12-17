/**
 * `createInheritedReach` probes each harness family's own config/binary for
 * an inherited connection and returns identity-only views (service/via/
 * authSource/health/removable/withheldFrom — never a secret, token, env, or
 * command value). claude/codex exec the real binary and gate on it via `requireBinary`.
 */

import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { ServiceConnectionView } from "@hyperidle/domain-model";
import { afterEach, describe, expect, test } from "vitest";
import { createInheritedReach } from "../inherited-reach.js";
import { requireBinary } from "./require-binary.js";

const temporaryDirectories: string[] = [];

async function temporaryDirectory(prefix: string): Promise<string> {
	const path = await mkdtemp(join(tmpdir(), prefix));
	temporaryDirectories.push(path);
	return path;
}

afterEach(async () => {
	await Promise.all(
		temporaryDirectories.splice(0).map((path) => rm(path, { recursive: true, force: true })),
	);
});

/**
 * `list()` projects facts into views — every field is identity/display only;
 * no secret, token, env, or command value may appear. `withheldFrom` holds
 * agent ids, never a credential.
 */
function assertIdentityOnly(facts: readonly ServiceConnectionView[]): void {
	for (const fact of facts) {
		expect(Object.keys(fact).sort()).toEqual([
			"authSource",
			"health",
			"id",
			"removable",
			"service",
			"via",
			"withheldFrom",
		]);
	}
}

describe("real-harness inherited reach", () => {
	describe("codex", () => {
		requireBinary("codex");

		test("reads isolated MCP identity", async () => {
			const home = await temporaryDirectory("isolated-codex-");
			await writeFile(
				join(home, "config.toml"),
				'[mcp_servers.isolated-codex]\ncommand = "node"\nargs = ["index.js"]\n',
			);
			const reach = createInheritedReach();
			await reach.refresh({ env: { ...process.env, CODEX_HOME: home } });
			const facts = reach.list();
			// InheritedConnectionFact.health "unknown" maps to ServiceConnectionView.health
			// "working" (anything != "needs-attention").
			expect(facts).toContainEqual(
				expect.objectContaining({
					service: "isolated-codex",
					authSource: "inherited",
					health: "working",
				}),
			);
			assertIdentityOnly(facts);
		});

		test("reports an honest none-state from an empty isolated home", async () => {
			const home = await temporaryDirectory("isolated-codex-empty-");
			const reach = createInheritedReach();
			await reach.refresh({ env: { ...process.env, CODEX_HOME: home } });
			expect(reach.list().filter((fact) => fact.id.startsWith("inherited:codex:"))).toEqual([]);
		});
	});

	describe("claude", () => {
		requireBinary("claude");

		test("reads isolated project MCP identity", async () => {
			const cwd = await temporaryDirectory("isolated-claude-");
			await writeFile(
				join(cwd, ".mcp.json"),
				JSON.stringify({
					mcpServers: {
						"isolated-claude": { command: "node", args: ["/tmp/not-present.js"], type: "stdio" },
					},
				}),
			);
			const reach = createInheritedReach();
			await reach.refresh({ cwd });
			const facts = reach.list().filter((fact) => fact.id.startsWith("inherited:claude-code:"));
			expect(facts).toContainEqual(
				expect.objectContaining({
					service: "isolated-claude",
					// "unknown" → "working"; "needs-attention" stays "needs-attention"
					health: expect.stringMatching(/^(needs-attention|working)$/),
				}),
			);
			assertIdentityOnly(facts);
		});
	});

	describe("environment", () => {
		// `gh` is the GitHub CLI, not a harness — Ruling 15. The binary is still required.
		requireBinary("gh");

		test("returns only identity fields from the real gh probe", async () => {
			const reach = createInheritedReach();
			await reach.refresh();
			const facts = reach.list();
			assertIdentityOnly(facts);
			const github = facts.find(({ service }) => service === "github");
			// Whether the real gh probe surfaces a github entry depends on this
			// machine's actual gh auth state.
			if (github) {
				// eslint-disable-next-line vitest/no-conditional-expect
				expect(github).toMatchObject({
					authSource: "inherited",
					health: "working",
				});
			}
		});
	});
});
