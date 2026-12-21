import { deliverPendingReports, type PendingReportDelivery } from "./deliver-pending-reports.js";

export function createPendingReportRetrier(
	delivery: Omit<PendingReportDelivery, "stopping">,
	intervalMs: number,
	onError: (error: unknown) => void,
): {
	trigger(): Promise<void>;
	start(): Promise<void>;
	stop(): Promise<void>;
} {
	let timer: ReturnType<typeof setInterval> | undefined;
	let active: Promise<void> | undefined;
	let started: Promise<void> | undefined;
	let drain: Promise<void> | undefined;

	function trigger(): Promise<void> {
		if (drain) return Promise.resolve();
		// A sweep can outlast the interval. Join it so only one writer acknowledges reports.
		active ??= deliverPendingReports({ ...delivery, stopping: () => !!drain })
			.catch(onError)
			.finally(() => {
				active = undefined;
			});
		return active;
	}
	return {
		trigger,
		start() {
			started ??= trigger().then(() => {
				if (drain) return;
				timer = setInterval(() => {
					void trigger();
				}, intervalMs);
				timer.unref();
			});
			return started;
		},
		stop() {
			clearInterval(timer);
			timer = undefined;
			drain ??= active ?? Promise.resolve();
			return drain;
		},
	};
}
