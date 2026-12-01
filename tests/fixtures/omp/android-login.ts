export default function (pi) {
	pi.registerProvider("fixture-android-login", {
		oauth: {
			name: "Fixture Android provider",
			async login({ onPrompt }) {
				const answer = await onPrompt({ message: "Enter the synthetic Android sign-in word" });
				if (answer !== "fixture-approve") throw new Error("Unexpected fixture answer");
				return "synthetic-android-sign-in-key";
			},
		},
	});
}
