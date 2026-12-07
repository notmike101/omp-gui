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
  pi.registerCommand("fixture-tui", {
    description: "Open the disposable native terminal control",
    async handler(_args, ctx) {
      await ctx.ui.custom((_ui, _theme, _keys, done) => ({
        render: () => ["Fixture terminal control. Press q."],
        handleInput: (input) => { if (input === "q") done(); },
        invalidate() {},
      }), { overlay: true });
      ctx.ui.notify("Fixture terminal control handled q", "info");
    },
  });
}
