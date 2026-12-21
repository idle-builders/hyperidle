/**
 * WebRTC huddle call: one RTCPeerConnection per remote participant. The joiner offers to
 * everyone already in the huddle; already-joined peers answer. Signaling travels over the WS
 * layer. ICE candidates arriving before the remote SDP is set are queued and flushed after.
 */
import { call } from "./api";
import { onDisconnect, onSignal, sendSignal } from "./live";

const ICE_SERVERS: RTCConfiguration = {
	iceServers: [{ urls: "stun:stun.cloudflare.com:3478" }],
};

const peers = new Map<string, RTCPeerConnection>();
let onProblemCallback: ((message: string) => void) | null = null;

/** Hear what went wrong during a call (Dictation off, connection lost). Pass null to stop. */
export function onHuddleProblem(cb: ((message: string) => void) | null): void {
	onProblemCallback = cb;
}

const callChangeListeners = new Set<() => void>();

function notifyCallChange(): void {
	for (const cb of callChangeListeners) cb();
}

/**
 * Subscribe to call state changes — fires whenever the active huddle id is set or cleared.
 * Returns an unsubscribe function, compatible with useSyncExternalStore.
 */
export function onCallChange(cb: () => void): () => void {
	callChangeListeners.add(cb);
	return () => {
		callChangeListeners.delete(cb);
	};
}
/** ICE candidates that arrived before setRemoteDescription; flushed once SDP is set. */
const iceCandidateQueues = new Map<string, RTCIceCandidateInit[]>();
const remoteAudios = new Map<string, HTMLAudioElement>();
let localStream: MediaStream | null = null;
let stopSignalListener: (() => void) | null = null;
let stopDisconnectListener: (() => void) | null = null;
/** Signals that arrive while macOS still asks about the microphone; answered once it opens. */
let earlySignals: Array<[string, string, unknown]> = [];
let muted = false;
let activeHuddleId: string | null = null;
let activeThreadId: string | null = null;
let activeSelf: string | null = null;
let speechStop: (() => Promise<void>) | null = null;
let speechWork = Promise.resolve();
let callGeneration = 0;

export function getActiveHuddleId(): string | null {
	return activeHuddleId;
}

/** False while the call waits for the microphone, which macOS may be asking the person about. */
export function isMicOpen(): boolean {
	return localStream !== null;
}

export function isMuted(): boolean {
	return muted;
}

function makeConnection(huddleId: string, remoteId: string): RTCPeerConnection {
	const pc = new RTCPeerConnection(ICE_SERVERS);
	peers.set(remoteId, pc);
	// Candidates can come before the offer; keep them.
	if (!iceCandidateQueues.has(remoteId)) iceCandidateQueues.set(remoteId, []);

	if (localStream) {
		for (const track of localStream.getTracks()) pc.addTrack(track, localStream);
	}

	pc.ontrack = (evt) => {
		if (peers.get(remoteId) !== pc) return;
		let audio = remoteAudios.get(remoteId);
		if (!audio) {
			audio = document.createElement("audio");
			audio.autoplay = true;
			document.body.appendChild(audio);
			remoteAudios.set(remoteId, audio);
		}
		audio.srcObject = evt.streams[0] ?? null;
	};

	pc.onicecandidate = (evt) => {
		if (evt.candidate && peers.get(remoteId) === pc) {
			sendSignal(huddleId, remoteId, { type: "candidate", candidate: evt.candidate });
		}
	};

	return pc;
}

async function flushCandidates(remoteId: string, pc: RTCPeerConnection): Promise<void> {
	if (peers.get(remoteId) !== pc) return;
	const q = iceCandidateQueues.get(remoteId) ?? [];
	iceCandidateQueues.set(remoteId, []);
	for (const c of q) {
		if (peers.get(remoteId) !== pc) return;
		await pc.addIceCandidate(new RTCIceCandidate(c));
	}
}

async function handleSignal(from: string, huddleId: string, data: unknown): Promise<void> {
	if (
		huddleId !== activeHuddleId ||
		from === activeSelf ||
		data === null ||
		typeof data !== "object"
	)
		return;
	const msg = data as {
		type?: string;
		sdp?: RTCSessionDescriptionInit;
		candidate?: RTCIceCandidateInit;
	};

	if (msg.type === "offer" && msg.sdp) {
		let pc = peers.get(from);
		if (!pc) pc = makeConnection(huddleId, from);
		await pc.setRemoteDescription(new RTCSessionDescription(msg.sdp));
		await flushCandidates(from, pc);
		if (peers.get(from) !== pc) return;
		const answer = await pc.createAnswer();
		if (peers.get(from) !== pc) return;
		await pc.setLocalDescription(answer);
		if (peers.get(from) !== pc) return;
		sendSignal(huddleId, from, { type: "answer", sdp: pc.localDescription });
	} else if (msg.type === "answer" && msg.sdp) {
		const pc = peers.get(from);
		if (!pc) return;
		await pc.setRemoteDescription(new RTCSessionDescription(msg.sdp));
		await flushCandidates(from, pc);
	} else if (msg.type === "candidate" && msg.candidate) {
		const pc = peers.get(from);
		if (pc?.remoteDescription) {
			await pc.addIceCandidate(new RTCIceCandidate(msg.candidate));
		} else {
			const q = iceCandidateQueues.get(from) ?? [];
			q.push(msg.candidate);
			iceCandidateQueues.set(from, q);
		}
	}
}

/**
 * Hands each 100 ms of microphone sound to the page. A processor with no outputs still runs, so
 * nothing is played back.
 */
const SOUND_TAP = `registerProcessor("sound-tap", class extends AudioWorkletProcessor {
	chunk = new Float32Array(1600);
	filled = 0;
	process(inputs) {
		for (const sample of inputs[0][0] ?? []) {
			this.chunk[this.filled++] = sample;
			if (this.filled === this.chunk.length) {
				this.port.postMessage(this.chunk);
				this.chunk = new Float32Array(1600);
				this.filled = 0;
			}
		}
		return true;
	}
});`;

/**
 * Sends the call's microphone track to the speech helper. That track has the call's echo
 * cancellation, so the other people coming out of the speakers are not written down as you.
 */
async function tapSound(
	stream: MediaStream,
	send: (samples: Float32Array) => void,
): Promise<() => void> {
	const context = new AudioContext({ sampleRate: 16000 });
	const url = URL.createObjectURL(new Blob([SOUND_TAP], { type: "text/javascript" }));
	try {
		await context.audioWorklet.addModule(url);
		const tap = new AudioWorkletNode(context, "sound-tap", { numberOfOutputs: 0 });
		tap.port.onmessage = (event: MessageEvent<Float32Array>) => send(event.data);
		context.createMediaStreamSource(stream).connect(tap);
		return () => void context.close();
	} catch (error) {
		void context.close();
		throw error;
	} finally {
		URL.revokeObjectURL(url);
	}
}

async function startSpeech(generation: number, stream: MediaStream): Promise<void> {
	const speech = window.__HYPERIDLE__?.speech;
	if (!speech || generation !== callGeneration) return;
	try {
		await speech.start(
			(spoken) => {
				if (generation !== callGeneration) return;
				if (spoken.kind === "error") {
					onProblemCallback?.(spoken.message);
				} else if (spoken.kind === "final" && spoken.text && activeThreadId) {
					void call("send_message", { threadId: activeThreadId, text: spoken.text });
				}
			},
			{ utterances: true },
		);
		if (generation !== callGeneration) {
			await speech.stop().catch(() => undefined);
			return;
		}
		const untap = await tapSound(stream, (samples) => {
			if (generation === callGeneration) speech.audio(samples);
		});
		if (generation !== callGeneration) {
			untap();
			await speech.stop().catch(() => undefined);
			return;
		}
		speechStop = () => {
			untap();
			return speech.stop();
		};
	} catch {
		await speech.stop().catch(() => undefined);
		if (generation === callGeneration) onProblemCallback?.("Dictation could not start.");
	}
}

/**
 * Begin a huddle call. `alreadyJoined` are the people already present; offer to each.
 * Returns why the call could not start (the microphone did not open), or null once it runs. A call
 * without a microphone leaves the huddle, so nobody waits on a silent person.
 */
export async function startHuddleCall(
	huddleId: string,
	self: string,
	threadId: string,
	alreadyJoined: readonly string[],
): Promise<string | null> {
	if (activeHuddleId) stopHuddleCall();
	const generation = ++callGeneration;
	activeHuddleId = huddleId;
	activeThreadId = threadId;
	activeSelf = self;
	// Someone may join while macOS asks about the microphone; their offer must not be lost.
	const receiveSignal = async (from: string, hId: string, data: unknown): Promise<void> => {
		try {
			await handleSignal(from, hId, data);
		} catch {
			// Invalid or late signaling cannot establish a peer connection.
		}
	};
	stopSignalListener = onSignal((from, hId, data) => {
		if (generation !== callGeneration || hId !== huddleId) return;
		if (localStream) void receiveSignal(from, hId, data);
		else earlySignals.push([from, hId, data]);
	});
	// The server takes you out when your connection drops, so the call here ends too.
	stopDisconnectListener = onDisconnect(() => {
		if (generation !== callGeneration) return;
		stopHuddleCall();
		onProblemCallback?.("The connection dropped, so you left the huddle. Join again.");
	});
	notifyCallChange();

	let stream: MediaStream;
	try {
		stream = await navigator.mediaDevices.getUserMedia({
			audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true },
		});
	} catch (error) {
		if (generation !== callGeneration) return null;
		stopHuddleCall();
		await call("adjust_thread", { id: threadId, message: { id: huddleId, huddle: "leave" } });
		return error instanceof DOMException && error.name === "NotAllowedError"
			? "The microphone is off for HyperIdle. Turn it on in System Settings → Privacy & Security → Microphone, then join again."
			: `The microphone could not start: ${error instanceof Error ? error.message : String(error)}`;
	}

	if (generation !== callGeneration) {
		for (const track of stream.getTracks()) track.stop();
		return null;
	}
	localStream = stream;
	if (muted) for (const track of stream.getAudioTracks()) track.enabled = false;

	const queued = earlySignals;
	earlySignals = [];
	for (const [from, hId, data] of queued) {
		await receiveSignal(from, hId, data);
		if (generation !== callGeneration) return null;
	}

	for (const remoteId of alreadyJoined) {
		if (remoteId === self || peers.has(remoteId)) continue;
		const pc = makeConnection(huddleId, remoteId);
		try {
			const offer = await pc.createOffer();
			if (peers.get(remoteId) === pc) await pc.setLocalDescription(offer);
			if (peers.get(remoteId) === pc) {
				sendSignal(huddleId, remoteId, { type: "offer", sdp: pc.localDescription });
			}
		} catch (error) {
			if (peers.get(remoteId) === pc) throw error;
		}
		if (generation !== callGeneration) return null;
	}

	notifyCallChange();
	// The desktop speech helper is shared. Finish stale startup or stop before replacing it.
	speechWork = speechWork.then(() => startSpeech(generation, stream)).catch(() => undefined);
	return null;
}

/**
 * Called whenever the huddle payload changes. Closes connections to people who have left;
 * new joiners will send an offer so no action needed here for them.
 */
export function updateHuddlePeople(
	people: readonly { readonly id: string; readonly leftAt: string | null }[],
): void {
	if (!activeHuddleId) return;
	const stillIn = new Set(people.filter((p) => p.leftAt === null).map((p) => p.id));
	for (const [remoteId, pc] of peers) {
		if (!stillIn.has(remoteId)) {
			pc.close();
			peers.delete(remoteId);
			iceCandidateQueues.delete(remoteId);
			const audio = remoteAudios.get(remoteId);
			if (audio) {
				audio.srcObject = null;
				audio.remove();
				remoteAudios.delete(remoteId);
			}
		}
	}
}

/** Mute or unmute. A muted track sends silence, so the speech helper writes nothing down either. */
export function muteHuddleCall(nowMuted: boolean): void {
	muted = nowMuted;
	for (const track of localStream?.getAudioTracks() ?? []) track.enabled = !nowMuted;
	notifyCallChange();
}

/** Close all peer connections and stop local audio. */
export function stopHuddleCall(): void {
	callGeneration++;
	for (const pc of peers.values()) pc.close();
	peers.clear();
	iceCandidateQueues.clear();
	for (const [, audio] of remoteAudios) {
		audio.srcObject = null;
		audio.remove();
	}
	remoteAudios.clear();
	for (const t of localStream?.getTracks() ?? []) t.stop();
	localStream = null;
	stopSignalListener?.();
	stopSignalListener = null;
	stopDisconnectListener?.();
	stopDisconnectListener = null;
	earlySignals = [];
	muted = false;
	const stopSpeech = speechStop;
	speechStop = null;
	if (stopSpeech) speechWork = speechWork.then(stopSpeech).catch(() => undefined);
	activeHuddleId = null;
	activeThreadId = null;
	activeSelf = null;
	notifyCallChange();
}
