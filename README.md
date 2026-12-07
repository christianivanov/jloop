<div align="center">

# jloop

**Check Java changes in seconds, not minutes.**

A tiny Rust CLI for Maven projects that compiles without Maven,
runs **only the tests your change affects**, and prints a summary short enough for an AI agent to read.

[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
![Status: pre-alpha](https://img.shields.io/badge/status-pre--alpha-orange.svg)
![Java 17+](https://img.shields.io/badge/java-17%2B-red.svg)
![Platforms: macOS · Linux](https://img.shields.io/badge/platforms-macOS%20%C2%B7%20Linux-lightgrey.svg)

</div>

---

> [!WARNING]
> jloop is a hobby project in early development. Every command below works on the sample projects
> in `tests/fixtures`, but jloop has not yet been checked against real projects: that is phase 3 of
> the [roadmap](#roadmap). Until then, keep running `mvn verify` before you trust a change.

## Why

AI coding agents (Claude Code, Cursor, Codex…) check their work by running `mvn test`.
On a real project that means a JVM start, a full Maven lifecycle and every test in the module,
followed by hundreds of lines of log that the agent has to read.

jloop replaces that inner loop:

```text
$ jloop test
FAIL 11 passed, 1 failed (12 of 2000 tests, 1.8s)
CuotaServiceTest.redondea:84
  expected 2.10 but was 2.15
  at CuotaService.redondear(CuotaService.java:41)
log: .jloop/last.log
```

There is no AI inside jloop. The AI is the one using it.
Maven is still the final word: run `mvn verify` before you finish.

## Promises

| | |
|---|---|
| **No false greens** | If `mvn test` would fail, `jloop test` does not say everything is fine. When in doubt, it runs more tests. |
| **Hands off `target/`** | Everything jloop writes lives in `.jloop/`. Maven's output is never touched. |
| **Honest about limits** | If something is not supported, jloop says so and runs Maven instead. No guessing. |
| **Offline** | No network access and no telemetry. Only Maven downloads things. |

## Quick start

```sh
cd my-maven-project
jloop init      # checks the project, runs `mvn test` once, records a baseline
# ... edit some code ...
jloop test      # compile, run the affected tests, print a short summary
```

`jloop init` also adds `.jloop/` to `.gitignore` and leaves a note for agents in `CLAUDE.md` / `AGENTS.md`:

```markdown
<!-- jloop:start -->
To check Java changes, run `jloop test` instead of `mvn test`.
Run `mvn verify` once before finishing the task.
<!-- jloop:end -->
```

## Commands

| Command | What it does |
|---|---|
| `jloop init` | Prepares the project and runs every test once |
| `jloop test` | Compiles and runs the affected tests |
| `jloop test --all` | Runs every test, without Maven |
| `jloop why <Test>` | Explains why a test was selected |
| `jloop clean` | Deletes `.jloop/` |

### Exit codes

| Code | Meaning |
|:---:|---|
| `0` | Everything that ran passed |
| `1` | Tests failed |
| `2` | Compilation failed |
| `3` | jloop or configuration error |

### Output

Built to be read by an agent: no colours when there is no terminal, no progress bars, at most 40 lines.

- Up to 10 failures, each with at most 5 stack frames, only from project classes.
- The 40-line limit wins. The summary (first line) and the `log:` line (last) always show; whole
  failures fill the space between them, and the rest are counted in `... and N more failures (see log)`.
  A failure is never cut in half.
- The full log is always in `.jloop/last.log`.
- Compilation errors come straight from `javac`, in English whatever your locale:

  ```text
  COMPILE ERROR 1 error in main sources (1.8s)
  src/main/java/com/example/loans/Money.java:21: error: cannot find symbol
          return of(amount.add(other.amnt));
                                    ^
    symbol:   variable amnt
    location: variable other of type Money
  log: .jloop/last.log
  ```

- If the test JVM dies (a crash, a test calling `System.exit`), the run is an error (exit code 3),
  never a pass:

  ```text
  ERROR the test JVM exited with code 1 before the tests finished (5.6s)
    it was running OnShutdownTest.stopsTheJvm
    finished before that: 12 passed, 1 skipped
  log: .jloop/last.log
  ```
- Nothing affected: `OK 0 affected tests. Nothing was verified beyond compilation.`
- Tests that ran only because they use Spring are counted in the summary:
  `OK 3 passed (3 of 4 tests, 3.5s, incl. 3 Spring tests)`.
- Falling back to Maven: `FALLBACK mvn test: pom.xml changed`, then the same summary built from
  `target/surefire-reports/*.xml`:

  ```text
  FALLBACK mvn test: src/main/resources/rates.properties changed
  FAIL 16 passed, 1 failed, 1 skipped (18 of 18 tests, 8.0s)
  RateTableTest.readsRatesFromTheClasspath:15
    expected: <3.10> but was: <3.20>
  log: .jloop/last.log
  ```

### Why did that test run?

`jloop why` explains the last `jloop test`, one test class at a time:

```text
$ jloop why RateSourceTest
com.example.loans.RateSourceTest ran in the last `jloop test`: it reaches a changed class
  RateSourceTest -> RateSource -> RateTable (changed)

$ jloop why MoneyTest
com.example.loans.MoneyTest did not run in the last `jloop test`: it does not reach any changed class
  changed: RateTable
```

Other answers: it failed in the run before, it uses the Spring context, `--all`, or Maven ran it.

## How it works

```text
             ┌────────────┐   ┌──────────────┐   ┌──────────────┐   ┌────────────┐
 edit ─────▶ │ javac      │──▶│ hash every   │──▶│ walk the     │──▶│ run tests  │──▶ summary
             │ whole      │   │ .class, diff │   │ class graph  │   │ in a fresh │
             │ module     │   │ vs. baseline │   │ to the tests │   │ JVM        │
             └────────────┘   └──────────────┘   └──────────────┘   └────────────┘
```

1. **Compile everything** with `javac` into a fresh directory: `main` first, then `test`.
   No incremental compilation in v0.1. It is simpler and avoids subtle bugs.
2. **Diff bytecode, not source.** Each `.class` is hashed and compared with the baseline.
   `javac` inlines `static final` constants into the classes that use them, so a changed constant
   also changes its users' bytecode and is caught for free.
3. **Follow the graph.** A small class-file reader written in Rust builds a dependency graph
   from each class's constant pool, superclass and interfaces:
   - *A depends on B* if any Utf8 entry in A names B (`com/x/B`, `Lcom/x/B;` or `com.x.B`).
     That covers annotations and literal `Class.forName("…")` too.
   - *Inheritance counts both ways*: if B implements S, then S depends on B. A test that only
     knows the interface still runs when Spring swaps in a changed implementation.
   - Inner classes (`Foo$Bar`) belong to `Foo`.
   - Old and new graphs are merged, so deleted classes are not lost.
4. **Add what failed last time.** Tests that failed in the previous run are rerun until they pass.
5. **Run in a fresh JVM.** A small Java runner drives the JUnit Platform Launcher and writes
   one JSON event per line to a file. If the JVM dies before the last line, that is an error,
   never a pass. The runner ships inside the jloop binary as source code: `jloop init` compiles
   it with your own `javac` against your project's JUnit Platform version, and recompiles it when
   either changes.

Tests that load a Spring context run on any change to `src/main`.

Changes to `pom.xml`, `.mvn/`, any resource or the JDK version make jloop hand over to Maven
(`mvn -X clean test`). When Maven passes, jloop learns the new setup from it and takes that code as
its new baseline; until then, every run goes to Maven.

## Scope (v0.1)

| Supported | Not yet |
|---|---|
| Maven, single module | Gradle, multi-module |
| Java 17+ | Kotlin, Groovy, Scala |
| JUnit Platform (JUnit 5 and 6) | TestNG, JUnit 4 without Vintage |
| Lombok and other annotation processors | Plugins that generate code |
| macOS and Linux | Windows |

`jloop init` detects anything out of scope and explains why. Surefire settings jloop cannot
reproduce (`argLine`, environment variables, test filters…) and plugins that run during `mvn test`
are listed, and the project is marked to always use Maven: `jloop test` then runs `mvn test` and
gives the same short summary.

## Roadmap

- [x] **Phase 1, run without Maven:** `init` and `test --all` on a sample project with JUnit and Lombok
- [x] **Phase 2, pick the tests:** class-file reader, dependency graph, `jloop test`, `jloop why`
- [ ] **Phase 3, prove it:** zero false greens under mutation testing on two real projects,
      timings in `BENCHMARK.md`
- [ ] **Phase 4 (maybe), stay warm:** a long-lived process that keeps `javac` hot, only if the
      numbers say startup matters

## Building

```sh
cargo build --release
```

Building needs only a recent stable Rust toolchain. Using jloop needs a JDK 17+ and Maven (or a
project with `./mvnw`), the same ones your project already builds with.

The end-to-end tests run Maven and `javac` on `tests/fixtures/sample`, so they need a JDK and Maven
too. `dev/setup-tools.sh` downloads a Temurin JDK and Maven into `~/.local/share/jloop-dev`
(checksums verified, nothing installed system-wide) and `dev/env.sh` puts them on the `PATH` of the
current shell:

```sh
./dev/setup-tools.sh
. dev/env.sh
cargo test
```

They take a few minutes, mostly spent in Maven. Set `JLOOP_SKIP_JAVA_TESTS=1` to run only the
Rust unit tests.

## License

[Apache-2.0](LICENSE)
