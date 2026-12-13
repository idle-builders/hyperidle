const MAX_QUICK_FAILURES = 7;
const MAX_DELAY_MS = 30_000;
const QUICK_FAILURE_WINDOW_MS = 10_000;
const STOP_TIMEOUT_MS = 3_000;

type RunnerProcess = Pick<
	Electron.UtilityProcess,
	"once" | "removeListener" | "postMessage" | "kill"
>;

export function superviseRunner(
	fork: () => RunnerProcess,
	notify: () => void,
	log: (message: string, data?: Record<string, unknown>) => void,
): () => Promise<void> {
	let child: RunnerProcess | null = null;
	let restartTimer: ReturnType<typeof setTimeout> | undefined;
	let stopPromise: Promise<void> | undefined;
	let quickFailures = 0;

	function onFailure(uptime: number): void {
		quickFailures = uptime < QUICK_FAILURE_WINDOW_MS ? quickFailures + 1 : 0;
		if (quickFailures >= MAX_QUICK_FAILURES) {
			log("runner gave up restarting after repeated crashes", { quickFailures });
			notify();
			return;
		}
		const delay = Math.min(MAX_DELAY_MS, 1_000 * 2 ** Math.max(0, quickFailures - 1));
		log("runner crashed, will restart", { quickFailures, delay });
		restartTimer = setTimeout(() => {
			restartTimer = undefined;
			launch();
		}, delay);
	}

	function launch(): void {
		const startedAt = performance.now();
		let launched: RunnerProcess;
		try {
			launched = fork();
		} catch (error) {
			log("runner fork failed", { error: String(error) });
			onFailure(performance.now() - startedAt);
			return;
		}
		child = launched;
		launched.once("exit", (code) => {
			child = null;
			log("runner process exited", { code });
			if (!stopPromise) onFailure(performance.now() - startedAt);
		});
	}

	launch();
	return () => {
		if (stopPromise) return stopPromise;
		clearTimeout(restartTimer);
		const running = child;
		if (!running) {
			stopPromise = Promise.resolve();
			return stopPromise;
		}

		stopPromise = new Promise<void>((resolve) => {
			const onExit = (): void => {
				clearTimeout(timer);
				resolve();
			};
			const timer = setTimeout(() => {
				running.removeListener("exit", onExit);
				log("runner shutdown timed out");
				try {
					running.kill();
				} catch (error) {
					log("runner termination failed", { error: String(error) });
				} finally {
					resolve();
				}
			}, STOP_TIMEOUT_MS);
			running.once("exit", onExit);
		});
		try {
			running.postMessage({ type: "shutdown" });
		} catch (error) {
			log("runner shutdown message failed", { error: String(error) });
		}
		return stopPromise;
	};
}
