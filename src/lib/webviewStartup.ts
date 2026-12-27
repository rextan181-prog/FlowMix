/** Send a readiness signal only after the committed React tree has had two
 * animation-frame opportunities. A hidden or dead page is not called ready. */
export interface FrameScheduler {
  requestAnimationFrame(callback: FrameRequestCallback): number;
  cancelAnimationFrame(handle: number): void;
}

export function afterPaintOpportunity(report: () => void, scheduler: FrameScheduler): () => void {
  let finished = false;
  let second: number | undefined;
  const first = scheduler.requestAnimationFrame(() => {
    if (finished) return;
    second = scheduler.requestAnimationFrame(() => {
      if (finished) return;
      finished = true;
      report();
    });
  });
  return () => {
    if (finished) return;
    finished = true;
    scheduler.cancelAnimationFrame(first);
    if (second !== undefined) scheduler.cancelAnimationFrame(second);
  };
}

/** Diagnostic only: a committed main mixer has accepted both backend values.
 * Do not change the separate first-paint readiness signal or retry IPC here. */
export function createMixerDataReporter(report: () => void): (hasConfig: boolean, hasSnapshot: boolean) => void {
  let reported = false;
  return (hasConfig, hasSnapshot) => {
    if (reported || !hasConfig || !hasSnapshot) return;
    reported = true;
    report();
  };
}
