# Files

- [Architecture Overview](overview.md) - The subsystem boundaries, ownership rules, and runtime control flow of the Turna Flutter application.
- [Persistence and State Ownership](persistence-and-state.md) - How Turna separates derived course cache, authoritative learner state, preferences, Drift schema migrations, seeding, backup recovery, and in-memory provider state.
- [Source Map](source-map.md) - Directory-by-directory map of Turna's Flutter app, native engine, authoring tools, assets, platform shells, tests, generated code, and vendored trees.
- [Startup, Dependency Injection, and Routing](startup-and-composition.md) - What Turna does before and after the first frame, how its two-track dependency graph is composed, and how routing guards decide between fast Home boot and first-run Splash seeding.
