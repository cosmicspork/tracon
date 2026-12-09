// The `_ms` keys that are durations rather than times: every other small
// `_ms` number in a fixture is an offset from now, applied at request time.
// Read by vite.config.ts (fixture mode) and scripts/ui-audit.mjs alike.
export const durations = new Set([
  'asleep_ms',
  'backoff_ms',
  'duration_ms',
  'idle_ms',
  'elapsed_ms',
  'ttl_ms',
  'timeout_ms',
  'wall_ms',
  'awake_ms',
  'waiting_ms',
  'oldest_age_ms',
])
