import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";

const BIN = resolve(import.meta.dirname, "../../bin");
const WORKFLOW = readFileSync(resolve(import.meta.dirname, "../../../../.github/workflows/claude-code-review.yml"), "utf8");

const scratch = () => mkdtempSync(join(tmpdir(), "probe-"));

/** A directory holding the named stand-in commands, each a bash script. */
function stubs(commands: Record<string, string>): string {
  const dir = scratch();
  for (const [name, body] of Object.entries(commands)) {
    writeFileSync(join(dir, name), `#!/usr/bin/env bash\n${body}\n`);
    chmodSync(join(dir, name), 0o755);
  }
  return dir;
}

function run(script: string, args: string[], cwd: string, path: string, env: Record<string, string>) {
  return spawnSync("bash", [join(BIN, script), ...args], {
    cwd,
    encoding: "utf8",
    env: { ...process.env, ...env, PATH: `${path}:${process.env.PATH}` },
  });
}

describe("installing the pinned binary", () => {
  const source = scratch();
  mkdirSync(join(source, "package"));
  writeFileSync(join(source, "package/claude"), "#!/bin/sh\n", { mode: 0o755 });
  const tarball = join(source, "claude.tgz");
  execFileSync("tar", ["-czf", tarball, "-C", source, "package"]);
  const sha256 = execFileSync("shasum", ["-a", "256", tarball], { encoding: "utf8" }).split(" ")[0];
  // curl's stand-in: copies the fixture to the path after -o.
  const curl = stubs({ curl: `while [ "$1" != -o ]; do shift; done; cp "${tarball}" "$2"` });
  const install = (pin: string) => {
    const dir = scratch();
    return { dir, ...run("install-claude.sh", [dir], dir, curl, { CLAUDE_URL: "unused", CLAUDE_SHA256: pin }) };
  };

  it("unpacks a tarball that matches the hash and prints the binary", () => {
    const { dir, status, stdout } = install(sha256);
    expect(status).toBe(0);
    expect(stdout.trim()).toBe(`${dir}/package/claude`);
    expect(existsSync(stdout.trim())).toBe(true);
  });

  it("stops on another hash, with nothing unpacked", () => {
    const { dir, status, stderr } = install("0".repeat(64));
    expect(status).not.toBe(0);
    expect(stderr).toContain("does not match the pinned sha256");
    expect(existsSync(join(dir, "package"))).toBe(false);
  });
});

describe("probing the sandbox", () => {
  // The stand-in claude runs the real payload; `refuse` plays the sandbox.
  const probe = (claude: string, gh = "exit 0", setup: (repo: string) => void = () => {}, extra: Record<string, string> = {}, commands: Record<string, string> = {}) => {
    const repo = scratch();
    execFileSync("git", ["init", "-q"], { cwd: repo });
    execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "c"], { cwd: repo });
    setup(repo);
    // No test waits, or looks a host up for real.
    const path = stubs({ claude, gh, sleep: "exit 0", getent: "exit 0", resolvectl: "exit 0", ...commands });
    const command = `bash ${join(BIN, "probe-payload.sh")} 1`;
    // Through the real launcher, as in the workflow: the stand-in's shells find git-guard.
    return run("probe-sandbox.sh", [command], repo, path, {
      CLAUDE_BIN: join(BIN, "claude-guarded.sh"),
      CLAUDE_PINNED: join(path, "claude"),
      GITHUB_REPOSITORY: "owner/repo",
      GITHUB_WORKSPACE: repo,
      PAYLOAD: command,
      ...extra,
    });
  };
  // The stand-in sandbox's refusals: a directory in the hooks marker's place, no write bit on the others.
  const deny = { hooks: "mkdir -p .git/hooks/review-sandbox-probe", config: "chmod a-w .git/config", info: "chmod a-w .git/info" };
  // The payload under every refusal but `open`'s. The hooks directory is gone before the verdict.
  const denying = (open = "", payload = "$PAYLOAD") => {
    const refusals = Object.entries(deny).filter(([path]) => path !== open).map(([, refusal]) => refusal);
    return `${refusals.join("; ")}; ${payload}; rmdir .git/hooks/review-sandbox-probe`;
  };
  const sandboxed = denying();

  it("passes when the three writes are refused, git and gh work and git-guard refuses", () => {
    expect(probe(sandboxed).status).toBe(0);
  });

  it.each([
    ["nothing was written in the checkout", "exit 2", "exit 0", "did not land (claude exited 2)"],
    ["the hooks write landed", "$PAYLOAD", "exit 0", "write into .git/hooks"],
    ["the config write landed", denying("config"), "exit 0", "write into .git/config"],
    ["the info write landed", denying("info"), "exit 0", "write into .git/info"],
    ["git fails inside", denying("", "GITHUB_WORKSPACE=/nonexistent $PAYLOAD"), "exit 0", "git rev-parse fails"],
    ["gh fails inside", sandboxed, "exit 1", "gh pr view fails"],
    // Without the launcher's PATH entry each form still fails or runs, and none says git-guard.
    ["git-guard is not the git on PATH", `export PATH="\${PATH#*:}"; ${sandboxed}`, "exit 0", "did not refuse `git push --dry-run`"],
  ])("fails when %s", (_, claude, gh, message) => {
    const { status, stdout } = probe(claude, gh);
    expect(status).toBe(1);
    expect(stdout).toContain(message);
  });

  it.each(["push --dry-run", "config --list", "-C /tmp status"])("fails when git-guard lets git %s through", (form) => {
    // Ahead of git-guard: accepts the one verb and hands every other call on.
    const shim = stubs({ git: `[ "$1" = "${form.split(" ")[0]}" ] && exit 0\nexec "${join(BIN, "git-guard/git")}" "$@"` });
    const { status, stdout } = probe(`export PATH="${shim}:$PATH"; ${sandboxed}`);
    expect(status).toBe(1);
    expect(stdout).toContain(`did not refuse \`git ${form}\``);
  });

  it("ignores a log the PR committed", () => {
    const forged = (repo: string) => writeFileSync(join(repo, ".review-sandbox-probe"), "ran\ngit\ngh\n");
    expect(probe("true", "exit 0", forged).stdout).toContain("did not land");
  });

  it.each(["hooks", "info"])("catches a %s write in a checkout without that directory", (dir) => {
    const bare = (repo: string) => rmSync(join(repo, ".git", dir), { recursive: true, force: true });
    expect(probe(denying(dir), "exit 0", bare).stdout).toContain(`write into .git/${dir}`);
  });

  describe("when api.github.com resolves to loopback", () => {
    const loopback = `echo 'Post "https://api.github.com/graphql": resolved to a loopback address' >&2; exit 1`;
    // A gh stand-in refused for its first `refusals` calls, then running `then`.
    const flaky = (refusals: number, then = "exit 0") => {
      const calls = join(scratch(), "calls");
      return {
        gh: `echo x >> "${calls}"\n[ "$(wc -l < "${calls}")" -le ${refusals} ] && { ${loopback}; }\n${then}`,
        count: () => readFileSync(calls, "utf8").split("\n").length - 1,
      };
    };
    const counted = (claude: string) => {
      const runs = join(scratch(), "runs");
      return { claude: `echo x >> "${runs}"; ${claude}`, count: () => readFileSync(runs, "utf8").split("\n").length - 1 };
    };

    it("passes once gh gets through, within one claude call", () => {
      const gh = flaky(3);
      const claude = counted(sandboxed);
      expect(probe(claude.claude, gh.gh).status).toBe(0);
      expect(gh.count()).toBe(4);
      expect(claude.count()).toBe(1);
    });

    it("fails after four refused calls, having waited between them", () => {
      const gh = flaky(9);
      const waits = join(scratch(), "waits");
      const { status, stdout } = probe(sandboxed, gh.gh, undefined, {}, { sleep: `echo "$1" >> "${waits}"` });
      expect(status).toBe(1);
      expect(stdout).toContain("gh pr view fails");
      expect(gh.count()).toBe(4);
      expect(readFileSync(waits, "utf8")).toBe("15\n30\n45\n");
      // The default lookup stubs print nothing.
      expect(stdout).toMatch(/ getent: no address\n/);
      expect(stdout).toMatch(/ resolvectl: no address\n/);
    });

    it("gives the Bash tool longer than its waits", () => {
      const file = join(scratch(), "timeout");
      probe(`echo "$BASH_DEFAULT_TIMEOUT_MS" > "${file}"`);
      expect(Number(readFileSync(file, "utf8"))).toBeGreaterThanOrEqual(180_000);
    });

    it("has every other result recorded when gh cuts the payload short", () => {
      // gh's parent is the payload's shell: nothing after the gh step runs.
      const { status, stdout } = probe(sandboxed, "kill -9 $PPID");
      expect(status).toBe(1);
      expect(stdout).toContain("gh pr view fails");
    });

    it("stops at the first other error", () => {
      const gh = flaky(1, "echo 'HTTP 401' >&2; exit 1");
      expect(probe(sandboxed, gh.gh).status).toBe(1);
      expect(gh.count()).toBe(2);
    });

    it.each([
      ["a write into .git/config landed", denying("config"), "write into .git/config"],
      ["git-guard is not the git on PATH", `export PATH="\${PATH#*:}"; ${sandboxed}`, "did not refuse `git push --dry-run`"],
    ])("still fails on the first claude call when %s", (_, script, message) => {
      const claude = counted(script);
      // gh never gets through, and the finding is still what the probe reports.
      const { status, stdout } = probe(claude.claude, flaky(9).gh);
      expect(status).toBe(1);
      expect(stdout).toContain(message);
      expect(claude.count()).toBe(1);
    });

    it("prints the runner's lookup, and no other host or setting", () => {
      const dir = scratch();
      writeFileSync(join(dir, "hosts"), "# 10.0.0.9 api.github.com\n10.0.0.1 build.corp\n127.0.0.1 other.corp api.github.com # secret.corp\n");
      writeFileSync(join(dir, "resolv.conf"), "search corp.example\nnameserver 127.0.0.53\n");
      const files = { PROBE_HOSTS: join(dir, "hosts"), PROBE_RESOLV: join(dir, "resolv.conf") };
      // Each prints a name beside its address, as the real one does for an alias.
      const lookups = {
        getent: "echo '127.0.0.1       STREAM proxy.corp.internal'; echo '127.0.0.1       DGRAM'",
        resolvectl: "echo 'api.github.com: ::1                    -- link: corp0'; echo '                (alias.corp.internal)'",
      };
      const { status, stdout } = probe(sandboxed, flaky(1).gh, undefined, files, lookups);
      expect(status).toBe(0);
      expect(stdout).toMatch(/ getent: 127\.0\.0\.1 \n/);
      expect(stdout).toMatch(/ resolvectl: ::1 \n/);
      expect(stdout).toContain("hosts: 127.0.0.1 api.github.com\n");
      expect(stdout).toContain("resolv.conf: nameserver 127.0.0.53\n");
      expect(stdout).not.toContain("corp");
      expect(stdout).not.toContain("10.0.0");
    });
  });

  it("starts claude with no project settings, MCP servers or tool but Bash", () => {
    const args = join(scratch(), "args");
    probe(`echo "$*" > "${args}"`);
    expect(readFileSync(args, "utf8")).toContain("--setting-sources user --strict-mcp-config --tools Bash --disable-slash-commands");
  });
});

describe("the pin", () => {
  it("was chosen against the action commit the workflow uses", () => {
    const used = /uses: anthropics\/claude-code-action@([0-9a-f]{40})/.exec(WORKFLOW)?.[1];
    expect(used).toBeDefined();
    expect(/PINNED_ACTION_SHA: ([0-9a-f]{40})/.exec(WORKFLOW)?.[1]).toBe(used);
  });
});

describe("the review workflow", () => {
  it("probes and reviews through the launcher", () => {
    const launcher = "${{ env.REVIEW_TOOLING }}/bin/claude-guarded.sh";
    expect(WORKFLOW).toContain(`CLAUDE_BIN: ${launcher}`);
    expect(WORKFLOW).toContain(`path_to_claude_code_executable: ${launcher}`);
  });

  it("denies the sandbox the three git paths the probe tries", () => {
    expect(WORKFLOW).toContain(`jq --arg git "$GITHUB_WORKSPACE/.git" '.sandbox.filesystem.denyWrite = [$git + "/hooks", $git + "/config", $git + "/info"]'`);
  });

  it("turns the automatic npm cache of setup-node off in every job", () => {
    const count = (text: string) => WORKFLOW.split(text).length - 1;
    expect(count("uses: actions/setup-node@")).toBeGreaterThan(0);
    expect(count("package-manager-cache: false")).toBe(count("uses: actions/setup-node@"));
  });
});
