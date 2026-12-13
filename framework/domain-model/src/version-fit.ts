/**
 * Version compatibility check between a desktop/runner client and a server.
 *
 * Compatible when both sides share the same MAJOR version (e.g. 1.x fits 1.y).
 * A different MAJOR forces an update (e.g. 1.x does not fit 2.x).
 * If either version lacks a leading number followed by a dot, allow the connection.
 */
export function versionFits(clientVersion: string, serverVersion: string): boolean {
	// @lore: Fail open on empty/unknown — partial deploys and dev builds must not block connections.
	if (!(clientVersion && serverVersion)) return true;
	const clientMajor = /^(\d+)\./.exec(clientVersion)?.[1];
	const serverMajor = /^(\d+)\./.exec(serverVersion)?.[1];
	if (!(clientMajor && serverMajor)) return true;
	return clientMajor === serverMajor;
}
