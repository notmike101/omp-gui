import { jsx, signal } from "@oh-my-pi/pi-tui";

export default function (pi) {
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
    async handler(_args, ctx) {
      let observed = false;
      await ctx.ui.custom((_ui, _theme, _keys, done) => ({
        render: (width) => ["Fixture terminal control. Press q.", observed ? "Fixture received arrow up" : `Fixture width: ${width}`],
        handleInput: (input) => {
          if (input === "\x1b[A") observed = true;
          if (input === "q") done();
        },
      }), { overlay: true });
      ctx.ui.notify("Fixture terminal control handled q", "info");
    },
  });
}
