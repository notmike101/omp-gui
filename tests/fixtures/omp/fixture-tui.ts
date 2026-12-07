import { jsx, signal } from "@oh-my-pi/pi-tui";

export default function (pi) {
  let repeatSkillInvocations = 0;
  pi.on("input", event => {
    if (event.text === "synthetic repeat skill alias") {
      return { text: `/skill:fixture-repeat hook invocation ${++repeatSkillInvocations}` };
    }
  });
  pi.registerCommand("fixture-presentation", {
    description: "Exercise keyed status and text widgets",
    async handler(args, ctx) {
      const clear = args.trim() === "clear";
      ctx.ui.setStatus("fixture-status", clear ? undefined : "Fixture status");
      ctx.ui.setWidget("fixture-above", clear ? undefined : ["Fixture above"]);
      ctx.ui.setWidget("fixture-below", clear ? undefined : ["Fixture below"], { placement: "belowEditor" });
    },
  });
  pi.registerCommand("fixture-node", {
    description: "Open a disposable declarative extension node",
    async handler(_args, ctx) {
      await ctx.ui.custom((_ui, _theme, _keys, done) => {
        const count = signal(0);
        return jsx("col", {
          children: () => `Fixture node count: ${count()}`,
          onKey: key => {
            if (key.raw === "\x1b[A") {
              count.set(count.peek() + 1);
              return true;
            }
            if (key.raw === "\r") {
              done(count());
              return true;
            }
            return false;
          },
        });
      });
      ctx.ui.notify("Fixture declarative node finished", "info");
    },
  });
  pi.registerCommand("fixture-tui", {
    description: "Open the disposable native terminal control",
    async handler(args, ctx) {
      const programmatic = args.trim() === "close";
      let observed = false;
      let handle;
      await ctx.ui.custom((_ui, _theme, _keys, done) => ({
        render: (width) => ["Fixture terminal control. Press q.", observed ? "Fixture received arrow up" : `Fixture width: ${width}`],
        handleInput: (input) => {
          if (input === "\x1b[A") observed = true;
          if (input === "q" && programmatic) {
            if (!handle.isFocused()) throw new Error("Fixture overlay lacks focus");
            handle.close();
            if (!handle.closed || handle.isFocused()) throw new Error("Fixture overlay did not close");
            queueMicrotask(() => done());
            return;
          }
          if (input === "q") done();
        },
      }), { overlay: true, onHandle: value => { handle = value; } });
      ctx.ui.notify(programmatic ? "Fixture closed the overlay and then completed" : "Fixture terminal control handled q", "info");
    },
  });
  pi.registerCommand("fixture-pointer", {
    description: "Open a disposable extension with clickable controls",
    async handler(args, ctx) {
      const chosen = await ctx.ui.custom((ui, _theme, _keys, done) => jsx("col", {
        children: () => [
          `Fixture pointer width: ${ui.size().columns}`,
          ...(ui.size().columns >= 64 ? ["Fixture pointer spacer"] : []),
          jsx("button", { text: "First target", actions: { click: "first" }, onAction: done }),
          jsx("button", { text: "Second target", actions: { click: "second" }, onAction: done }),
        ],
      }), { overlay: true, fullscreen: args.trim() === "fullscreen", mouse: "any" });
      ctx.ui.notify(`Fixture pointer selected ${chosen}`, "info");
    },
  });
  pi.registerCommand("fixture-external-editor", {
    description: "Edit a disposable draft in the extension terminal",
    async handler(_args, ctx) {
      const { getEditorCommand, openInEditor } = await import("@oh-my-pi/pi-coding-agent/utils/external-editor");
      const edited = await ctx.ui.custom((ui, _theme, _keys, done) => ({
        render: () => ["Fixture extension ready to edit"],
        handleInput: key => {
          if (key === "e") {
            void ui.suspend(() => openInEditor(getEditorCommand(), "initial fixture"))
              .then(done, error => done(`error: ${error.message}`));
          }
        },
      }));
      ctx.ui.notify(`Fixture external editor returned ${edited}`, "info");
    },
  });
}
