# Onefinity MASSO fork

Target johnktims/carvepath-masso explicitly for pull requests. Never target upstream. Track work and record reviews on the assigned Multica ticket. Keep private evidence, VM recordings, customer files and internal links out of public commits, PRs, logs and artifacts.

GitHub Actions runs formatting, engine tests in debug and release, plugin and exporter tests, Clippy and package builds. Run focused local checks for development or diagnosis. Avoid repeating the full CI suite locally.

An independent AI reviewer must inspect the current diff, geometry, controller behavior and regression coverage and record findings and the exact commit in Multica. Verify both CI jobs passed for that commit. Recheck changes after pushes. Keep required offline SolidCraft verification and owner approval to merge. Never operate physical CNC hardware.
