/**
 * Version compatibility check between a desktop/runner client and a server.
 *
 * Nonempty versions must match exactly, including patch and prerelease.
 * An empty version on either side allows the connection.
 */
export function versionFits(clientVersion: string, serverVersion: string): boolean {
	if (!(clientVersion && serverVersion)) return true;
	return clientVersion === serverVersion;
}
