export function connect(handle: { readonly port: number }, token: string): WebSocket {
	return new WebSocket(`ws://127.0.0.1:${handle.port}/api/ws?token=${encodeURIComponent(token)}`);
}

export function waitForOpen(ws: WebSocket): Promise<void> {
	return new Promise((resolve, reject) => {
		ws.addEventListener("open", () => resolve(), { once: true });
		ws.addEventListener(
			"error",
			(evt) => {
				const e = evt as ErrorEvent;
				const underlying = e.error instanceof Error ? e.error.message : String(e.error ?? "");
				const detail = underlying ? ` (${underlying})` : "";
				reject(new Error(`ws error: ${e.message ?? "unknown"}${detail}`));
			},
			{ once: true },
		);
	});
}

type Frame = Record<string, unknown>;
type Matches = (frame: Frame) => boolean;

function nextFrame(ws: WebSocket, matches: Matches, timeoutMs: number): Promise<Frame | undefined> {
	return new Promise((resolve) => {
		const timer = setTimeout(() => finish(undefined), timeoutMs);
		function finish(frame: Frame | undefined): void {
			clearTimeout(timer);
			ws.removeEventListener("message", onMessage);
			resolve(frame);
		}
		function onMessage(evt: MessageEvent): void {
			if (typeof evt.data !== "string") return;
			let frame: Frame;
			try {
				frame = JSON.parse(evt.data);
			} catch {
				return;
			}
			if (matches(frame)) finish(frame);
		}
		ws.addEventListener("message", onMessage);
	});
}

export async function waitForFrame(
	ws: WebSocket,
	matches: Matches,
	timeoutMs = 5000,
): Promise<Frame> {
	const frame = await nextFrame(ws, matches, timeoutMs);
	if (!frame) throw new Error("timed out waiting for the expected websocket frame");
	return frame;
}

export async function assertNoFrame(
	ws: WebSocket,
	matches: Matches,
	timeoutMs = 800,
): Promise<void> {
	const frame = await nextFrame(ws, matches, timeoutMs);
	if (frame) throw new Error(`unexpected frame arrived: ${JSON.stringify(frame)}`);
}
