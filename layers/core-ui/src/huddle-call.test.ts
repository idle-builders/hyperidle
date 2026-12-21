import { afterEach, beforeEach, expect, it, vi } from "vitest";

const { call, onSignal, sendSignal } = vi.hoisted(() => ({
	call: vi.fn(),
	onSignal: vi.fn(() => vi.fn()),
	sendSignal: vi.fn(),
}));
vi.mock("./api", () => ({ call }));
vi.mock("./live", () => ({
	onDisconnect: () => vi.fn(),
	onSignal,
	sendSignal,
}));

function deferred<T>() {
	let resolve!: (value: T) => void;
	let reject!: (reason: unknown) => void;
	const promise = new Promise<T>((done, fail) => {
		resolve = done;
		reject = fail;
	});
	return { promise, resolve, reject };
}

const getUserMedia = vi.fn();

beforeEach(() => {
	vi.resetModules();
	getUserMedia.mockReset();
	call.mockReset();
	onSignal.mockReset().mockImplementation(() => vi.fn());
	sendSignal.mockReset();
	vi.stubGlobal("navigator", { mediaDevices: { getUserMedia } });
	vi.stubGlobal("window", {});
});

afterEach(() => vi.unstubAllGlobals());

it("stops tracks granted after the call ends", async () => {
	const mic = deferred<MediaStream>();
	getUserMedia.mockReturnValueOnce(mic.promise);
	const { startHuddleCall, stopHuddleCall, isMicOpen } = await import("./huddle-call");
	const pending = startHuddleCall("first", "self", "thread", []);
	stopHuddleCall();
	const stop = vi.fn();
	mic.resolve({ getTracks: () => [{ stop }] } as unknown as MediaStream);
	await pending;

	expect(stop).toHaveBeenCalledOnce();
	expect(isMicOpen()).toBe(false);
});

it("leaves a replacement call alone when the previous mic request rejects", async () => {
	const mic = deferred<MediaStream>();
	getUserMedia.mockReturnValueOnce(mic.promise).mockResolvedValueOnce({ getTracks: () => [] });
	const { startHuddleCall, stopHuddleCall, getActiveHuddleId } = await import("./huddle-call");
	const pending = startHuddleCall("first", "self", "thread", []);
	stopHuddleCall();
	await startHuddleCall("next", "self", "thread", []);
	mic.reject(new Error("permission failed"));
	await pending;

	expect(getActiveHuddleId()).toBe("next");
	expect(call).not.toHaveBeenCalled();
});

it("does not send an offer completed after hangup", async () => {
	const offer = deferred<RTCSessionDescriptionInit>();
	const setLocalDescription = vi.fn();
	vi.stubGlobal(
		"RTCPeerConnection",
		class {
			createOffer = () => offer.promise;
			setLocalDescription = setLocalDescription;
			close = vi.fn();
		},
	);
	getUserMedia.mockResolvedValue({ getTracks: () => [] });
	const { startHuddleCall, stopHuddleCall } = await import("./huddle-call");
	const { sendSignal } = await import("./live");
	const pending = startHuddleCall("first", "self", "thread", ["remote"]);
	await Promise.resolve();
	stopHuddleCall();
	offer.resolve({ type: "offer" });
	await pending;

	expect(setLocalDescription).not.toHaveBeenCalled();
	expect(sendSignal).not.toHaveBeenCalled();
});

it("stops the speech helper if it finishes starting after hangup", async () => {
	const starting = deferred<void>();
	const speech = {
		start: vi.fn(() => starting.promise),
		stop: vi.fn().mockResolvedValue(undefined),
	};
	vi.stubGlobal("window", { __HYPERIDLE__: { speech } });
	// An addModule failure also exposes an attempt to tap audio after the call stops.
	const addModule = vi.fn().mockResolvedValue(undefined);
	vi.stubGlobal(
		"AudioContext",
		class {
			audioWorklet = { addModule };
			close = vi.fn();
			createMediaStreamSource = () => ({ connect: vi.fn() });
		},
	);
	vi.stubGlobal(
		"AudioWorkletNode",
		class {
			port = {};
		},
	);
	getUserMedia.mockResolvedValue({ getTracks: () => [] });
	const { startHuddleCall, stopHuddleCall } = await import("./huddle-call");
	await startHuddleCall("first", "self", "thread", []);
	await vi.waitFor(() => expect(speech.start).toHaveBeenCalledOnce());
	stopHuddleCall();
	starting.resolve();
	await vi.waitFor(() => expect(speech.stop).toHaveBeenCalledOnce());
	expect(addModule).not.toHaveBeenCalled();
});

it("keeps the peer that answered an offer queued during microphone permission", async () => {
	const close = vi.fn();
	const offer = vi.fn();
	vi.stubGlobal("RTCSessionDescription", class {});
	vi.stubGlobal(
		"RTCPeerConnection",
		class {
			setRemoteDescription = vi.fn();
			createAnswer = vi.fn();
			setLocalDescription = vi.fn();
			createOffer = offer;
			close = close;
		},
	);
	getUserMedia.mockResolvedValue({ getTracks: () => [] });
	const { startHuddleCall, stopHuddleCall } = await import("./huddle-call");
	const { onSignal, sendSignal } = await import("./live");
	const pending = startHuddleCall("first", "self", "thread", ["remote"]);
	vi.mocked(onSignal).mock.calls[0]?.[0]("remote", "first", { type: "offer", sdp: {} });
	await pending;
	stopHuddleCall();
	expect(sendSignal).toHaveBeenCalledOnce();
	expect(offer).not.toHaveBeenCalled();
	expect(close).toHaveBeenCalledOnce();
});

it("closes audio context and stops speech when hangup happens during audio worklet setup", async () => {
	const workletReady = deferred<void>();
	const closeContext = vi.fn();
	const speech = {
		start: vi.fn().mockResolvedValue(undefined),
		stop: vi.fn().mockResolvedValue(undefined),
		audio: vi.fn(),
	};
	vi.stubGlobal("window", { __HYPERIDLE__: { speech } });
	vi.stubGlobal(
		"AudioContext",
		class {
			audioWorklet = { addModule: vi.fn(() => workletReady.promise) };
			close = closeContext;
			createMediaStreamSource = () => ({ connect: vi.fn() });
		},
	);
	vi.stubGlobal(
		"AudioWorkletNode",
		class {
			port = {};
		},
	);
	getUserMedia.mockResolvedValue({ getTracks: () => [] });
	const { startHuddleCall, stopHuddleCall } = await import("./huddle-call");
	await startHuddleCall("first", "self", "thread", []);
	await vi.waitFor(() => expect(speech.start).toHaveBeenCalledOnce());
	stopHuddleCall();
	workletReady.resolve();
	await vi.waitFor(() => expect(speech.stop).toHaveBeenCalledOnce());
	expect(closeContext).toHaveBeenCalledOnce();
});
