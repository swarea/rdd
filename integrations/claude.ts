import type { Register } from "claude-code";

const installation = { program: "", profile: "" };

type Decision = {
  model: string;
  effort: "low" | "medium" | "high" | "xhigh" | "max" | null;
  seed?: string;
  dimensions?: unknown[];
};

// Draws once for each new request in the main loop and applies the draw to
// every model request of that turn: the first one, the steps after tool
// calls, and retries. Subagent steps are left to the subagent hook.
export const register: Register = (on) => {
  const held = new Map<string, Decision>();

  on("turn.start", async ($, e, next) => {
    // A continuation has no text; a subagent's loop has an agent id.
    if (e.agentId !== undefined || e.text === "") return next(e);
    try {
      const run = await $.process.run([installation.program, "__claude-draw", installation.profile], {
        timeoutMs: 3000,
      });
      if (run.exitCode !== 0) {
        throw new Error(run.stderr.trim().split("\n").at(-1) || "the sampler failed");
      }
      const answer = JSON.parse(run.stdout) as Decision | "native";
      if (answer === "native") return next(e);
      held.set(e.turnId, answer);
      $.ui.status(`RDD · ${answer.model}${answer.effort ? ` · ${answer.effort}` : ""}`);
      // Record the draw for rdd watch. Observation never fails the request.
      const session = await $.session.id().catch(() => undefined);
      await $.process
        .run([installation.program, "__record"], {
          timeoutMs: 3000,
          stdin: JSON.stringify({
            v: 1,
            time_ms: 0,
            host: "claude",
            event: "request",
            ...(session ? { session } : {}),
            state: "requested",
            instrument: "reels",
            dimensions: answer.dimensions ?? [],
            selection: { model: answer.model, ...(answer.effort ? { effort: answer.effort } : {}) },
            ...(answer.seed ? { seed: answer.seed } : {}),
          }),
        })
        .catch(() => undefined);
    } catch (error) {
      // Leave the request to Claude Code rather than keep an earlier draw.
      $.ui.status(`RDD unmanaged · ${error instanceof Error ? error.message : "sampler unavailable"}`);
    }
    return next(e);
  });

  on("turn.step", async function* ($, e, next) {
    const decision = e.agentId === undefined ? held.get(e.turnId) : undefined;
    if (!decision) return yield* next(e);
    return yield* next({
      ...e,
      model: decision.model,
      ...(decision.effort ? { effort: decision.effort } : {}),
    });
  });

  on("turn.complete", async ($, e, next) => {
    const result = await next(e);
    held.delete(e.turnId);
    return result;
  });
};
