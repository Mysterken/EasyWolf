# Execution Trace Schema (`*.trace.jsonl`, v1)

`wolf_core::trace` provides a zero-cost, `no_std`-friendly observer hook (`TraceSink` and `TraceHandle`) on `EventWorld`. When no sink is attached (`TraceHandle::off()`, the default), each hook is a single `Option` check with no allocations and no effect on simulation behavior.

The `wolf-host` headless runner (`cargo run -p wolf-host --example run_scenario -- <scenario-dir>`) attaches a `TraceSink`, replays scripted inputs tick by tick, and emits `engine.trace.jsonl` in schema v1.

## Line Format

Each line is a JSON object representing one update tick `t`:

```json
{
  "t": 412,
  "cmds": [{"ev": 17, "pg": 0, "cc": 111, "ip": 6, "args": [1100000, 0, 0]}],
  "vars": [{"k": "sys", "i": "14", "old": 0, "new": 1}, {"k": "cdb", "i": "3:12:4", "old": 5, "new": 6}],
  "hero": {"x": 640, "y": 512, "dir": 2, "vx": 0, "vy": 0},
  "evts": [{"id": 17, "x": 704, "y": 512, "dir": 4, "vis": 1}],
  "wait": {"msg": 1, "key": 0, "timer": 0}
}
```

| Field | Meaning |
| :--- | :--- |
| `t` | Monotonic update tick index. |
| `cmds` | Event commands started during tick `t` (`ev`: event ID, `pg`: page index, `cc`: command code, `ip`: instruction pointer, `args`: raw integer operands). |
| `vars` | Variable writes during tick `t` (`k`: `sys` / `self` / `common` / `cself` / `udb` / `cdb` / `sdb` / `str`, `i`: slot or `owner:slot` or `type:data:field`, `old`, `new`). |
| `hero` | Hero position and velocity in raw half-tile/pixel units (`x`, `y`, `dir`, `vx`, `vy`). |
| `evts` | Active map events (`id`, `x`, `y`, `dir`, `vis`). |
| `wait` | Active wait flags (`msg`, `key`, `timer`). |
| `draw` | Optional ordered draw list (`z`, `layer`, `id`). |
| `dump` | Optional full-state snapshot at declared `checkpoints`. |
