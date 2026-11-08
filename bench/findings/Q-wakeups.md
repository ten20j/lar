# Q: why macOS wakeups read 0 in one run and 624 a minute in another

**Cause (found by experiment, not yet re-measured on a soak):** the sampler ran `top -l 2 -s 1 -pid <pid> -stats pid,idlew,th` and treated the IDLEW column as a count over the one-second interval, then multiplied by 60. But `top`'s default event mode is *absolute* (`man top`: `-c e`), so IDLEW is a counter since the process started. Checked on pid 1: default mode printed 4459; `-c d` (delta) printed 0; `-c a` (accumulative, since top launched) printed 0; `-c e` printed 4459.

So the old figure was "lifetime idle wakeups x 60", sampled at a random moment. A fresh `lar` had few lifetime wakeups (0 in the 10-minute run); the number depends on process age and on a counter that only grows. 623.8 per min is about 10.4 lifetime wakeups on average, which is plausible for an average over samples taken from a young process. It says nothing about the rate.

**Fix (card Q):** `sample_macos` now passes `-c a`, so the second `top` sample counts events since `top` launched, about one second. That matches the x 60 scaling. Delta mode (`-c d`) also gives a rate but reports 0 threads, so it can't replace the thread read. In accumulative mode the thread column can read `total/running` (seen as `4/2` for pid 1); `parse_top` now takes the part before the slash.

**Caveats:** a one-second window of a process that wakes a few times a minute will mostly read 0 and occasionally 60, so the per-run average over many samples is the number to trust, and it is a coarse one. Not verified against a long run of `lar`; the next macOS idle run should show a small, stable figure instead of a drifting one. Linux is unaffected (it uses voluntary context switches).
