import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const CHECK_INTERVAL_MS = 24 * 60 * 60 * 1000;
export const RELEASES_URL = "https://api.github.com/repos/idle-builders/hyperidle/releases";

export interface UpdateCheckState {
	lastCheckedAt: number;
}

export function parseVersion(version: string): [number, number, number, string] | undefined {
	const match = /^v?(\d+)\.(\d+)\.(\d+)(?:-(rc\.\d+))?$/.exec(version);
	if (!match) return undefined;

	const [, major, minor, patch, rc] = match;
	return [Number(major), Number(minor), Number(patch), rc ?? ""];
}

export function isNewer(current: string, candidate: string): boolean {
	const installed = parseVersion(current);
	const available = parseVersion(candidate);
	if (!(installed && available)) return false;

	const [currentMajor, currentMinor, currentPatch, currentRc] = installed;
	const [nextMajor, nextMinor, nextPatch, nextRc] = available;
	if (nextMajor !== currentMajor) return nextMajor > currentMajor;
	if (nextMinor !== currentMinor) return nextMinor > currentMinor;
	if (nextPatch !== currentPatch) return nextPatch > currentPatch;

	if (!currentRc) return false;
	return !nextRc || Number(nextRc.slice(3)) > Number(currentRc.slice(3));
}

export function shouldCheck(state: UpdateCheckState, nowMs: number): boolean {
	return nowMs - state.lastCheckedAt >= CHECK_INTERVAL_MS;
}

export interface GitHubAsset {
	name: string;
	browser_download_url: string;
}

export function pickDownloadUrl(
	assets: GitHubAsset[],
	arch: string = process.arch,
): string | undefined {
	return assets.find((asset) => asset.name.endsWith(`-${arch}.dmg`))?.browser_download_url;
}

interface GitHubRelease {
	tag_name: string;
	draft: boolean;
	assets: GitHubAsset[];
}

export interface UpdateResult {
	version: string;
	downloadUrl: string;
}

export async function checkForUpdate(
	currentVersion: string,
	stateDir: string,
): Promise<UpdateResult | null> {
	const statePath = join(stateDir, "update-check.json");
	const nowMs = Date.now();
	let lastCheckedAt = 0;
	try {
		const state = JSON.parse(readFileSync(statePath, "utf-8")) as Partial<UpdateCheckState> | null;
		if (typeof state?.lastCheckedAt === "number" && Number.isFinite(state.lastCheckedAt)) {
			lastCheckedAt = state.lastCheckedAt;
		}
	} catch {
		// A missing or unreadable file is treated as a first check.
	}
	if (!shouldCheck({ lastCheckedAt }, nowMs)) return null;

	try {
		// Record the attempt before fetching so an outage still counts toward the daily limit.
		writeFileSync(statePath, JSON.stringify({ lastCheckedAt: nowMs }));
		const response = await fetch(RELEASES_URL, {
			headers: { Accept: "application/vnd.github+json" },
			signal: AbortSignal.timeout(10_000),
		});
		if (!response.ok) return null;

		const releases = (await response.json()) as GitHubRelease[];
		let update: UpdateResult | null = null;
		for (const release of releases) {
			if (release.draft || !isNewer(update?.version ?? currentVersion, release.tag_name)) continue;
			const downloadUrl = pickDownloadUrl(release.assets);
			if (downloadUrl) update = { version: release.tag_name.replace(/^v/, ""), downloadUrl };
		}
		return update;
	} catch {
		return null;
	}
}
