export default function (pi) {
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
