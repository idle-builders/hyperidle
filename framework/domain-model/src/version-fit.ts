/**
 * Version compatibility check between a desktop/runner client and a server.
 *
 * Rule: same major.minor fits (1.0.x and 1.0.y fit; 1.0.x and 1.1.x do not).
 * Fail-open: unknown or malformed versions are assumed compatible so a missing
 * version field never blocks a connection.
 */
export function versionFits(clientVersion: string, serverVersion: string): boolean {
	const [cMaj, cMin] = clientVersion.split(".");
	const [sMaj, sMin] = serverVersion.split(".");
	// Malformed or missing → assume compatible.
	if (!(cMaj && cMin) || !(sMaj && sMin)) return true;
	return cMaj === sMaj && cMin === sMin;
}
