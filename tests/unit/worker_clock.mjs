import { isMainThread } from 'node:worker_threads';

// The hand-back test synchronizes its pthreads on changes of state. A polling
// sched_yield calls emscripten_get_now even when no worker has made progress.
if (!isMainThread) {
  Object.defineProperty(performance, 'now', {
    value() { throw new Error('worker polled the host clock during the hand-back test'); },
  });
}
