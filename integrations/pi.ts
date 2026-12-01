import { execFile } from "node:child_process";
import { performance } from "node:perf_hooks";
import { getSupportedThinkingLevels, type Model, type Api } from "@earendil-works/pi-ai";
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";

const installation = { program: "", profile: "" };

type Decision = {
  provider: string;
  model: string;
  effort: ReturnType<typeof getSupportedThinkingLevels>[number];
  strategy: string;
  guidance: string;
};

function catalogEntry(model: Model<Api>) {
  return { provider: model.provider, model: model.id, efforts: getSupportedThinkingLevels(model) };
}

function sample(snapshot: object, signal?: AbortSignal): Promise<Decision | null> {
  return new Promise((resolve, reject) => {
    const child = execFile(
      installation.program,
      ["__pi-draw", installation.profile],
      { timeout: 1500, maxBuffer: 32 * 1024, windowsHide: true, signal },
      (error, stdout, stderr) => {
        if (error) {
          reject(new Error(
            stderr.trim().split("\n").at(-1) || "sampler unavailable. Check the RDD installation",
          ));
          return;
        }
        try {
          resolve(JSON.parse(stdout));
        } catch {
          reject(new Error("sampler returned invalid output"));
        }
      },
    );
    // execFile reports process errors and timeout through its callback.
    child.stdin?.on("error", () => {});
    child.stdin?.end(JSON.stringify(snapshot));
  });
}

function report(ctx: ExtensionContext, message: string, error = false) {
  if (ctx.mode === "tui") {
    ctx.ui.setStatus("rdd", message);
    if (error) ctx.ui.notify(message, "warning");
  } else if (error) {
    process.stderr.write(message + "\n");
  }
}

export default function rdd(pi: ExtensionAPI) {
  let enabled = true;
  let submitted = false;
  let commitment: { decision: Decision; time: number } | undefined;

  const reset = () => {
    submitted = false;
    commitment = undefined;
  };
  pi.on("session_start", (_event, ctx) => {
    reset();
    if (enabled) report(ctx, "RDD ready");
  });
  pi.on("session_tree", (_event, ctx) => {
    reset();
    if (enabled) report(ctx, "RDD ready");
  });

  pi.registerCommand("rdd", {
    description: "Show RDD status or switch request sampling on or off",
    getArgumentCompletions: (prefix) => ["on", "off"]
      .filter((arg) => arg.startsWith(prefix)).map((arg) => ({ value: arg, label: arg })),
    handler: async (args, ctx) => {
      const command = args.trim();
      if (command === "on" || command === "off") {
        enabled = command === "on";
        reset();
      } else if (command) {
        ctx.ui.notify("Use /rdd, /rdd on, or /rdd off", "warning");
        return;
      }
      ctx.ui.notify(enabled ? "RDD request sampling is on" : "RDD request sampling is off", "info");
      if (command) ctx.ui.setStatus("rdd", enabled ? "RDD ready" : undefined);
    },
  });

  pi.on("input", (event, ctx) => {
    if (ctx.isIdle() && event.streamingBehavior === undefined) {
      submitted = event.source === "interactive" || event.source === "rpc";
    }
  });

  pi.on("before_agent_start", async (event, ctx) => {
    const authorized = submitted;
    submitted = false;
    if (!enabled || !authorized || event.messageType !== "user" || !ctx.model) return;

    try {
      const current = ctx.model;
      const scope = ctx.scopedModels;
      const available = ctx.modelRegistry.getAvailable().filter((model) =>
        scope.length === 0 || scope.some(({ model: scoped }) =>
          scoped.provider === model.provider && scoped.id === model.id,
        ),
      );
      const decision = await sample({
        current: catalogEntry(current),
        models: available.map(catalogEntry),
        elapsed_seconds: commitment ? (performance.now() - commitment.time) / 1000 : null,
      }, ctx.signal);
      if (decision) {
        const target = current.provider === decision.provider && current.id === decision.model
          ? current
          : available.find((model) => model.provider === decision.provider && model.id === decision.model);
        if (!target || !getSupportedThinkingLevels(target).includes(decision.effort)) {
          throw new Error("selected settings are outside Pi's available catalog");
        }
        if (target !== current && !await pi.setModel(target)) {
          throw new Error("Pi rejected the selected model");
        }
        if (ctx.model?.provider !== target.provider || ctx.model?.id !== target.id) {
          throw new Error("Pi reports a different model");
        }
        pi.setThinkingLevel(decision.effort);
        if (pi.getThinkingLevel() !== decision.effort) {
          throw new Error("Pi reports a different thinking level");
        }
        commitment = { decision, time: performance.now() };
        report(ctx, `RDD · ${decision.provider}/${decision.model} · ${decision.effort} · ${decision.strategy}`);
      }
      if (commitment) {
        event.systemPromptOptions.promptGuidelines.push(
          `RDD approach for this request. ${commitment.decision.guidance} Apply this guidance within the user's task, requested output format, repository instructions, and existing permissions.`,
        );
      }
    } catch (error) {
      report(ctx, `RDD could not complete the draw. ${error instanceof Error ? error.message : "Unexpected error"}`, true);
    }
  });
}
