# ADR 0002: Pure, time-injected behaviour and timer-on-demand rendering

Date: 2026-12-09. Status: accepted.

**Decision.** The animation player and behaviour engine never read the clock or
an RNG themselves; callers pass `now_ms` and a seed. Each returns the next time
it needs to run, and the desktop sets a single timer for the earliest.

**Why.** Deterministic tests for every behaviour rule, and an idle companion
that wakes the CPU only when a frame actually changes (single-frame poses and
hidden windows cost nothing).
