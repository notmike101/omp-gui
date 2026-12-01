import { createHash, randomBytes } from "node:crypto";

export default function (pi) {
	pi.registerProvider("fixture-oauth", {
		baseUrl: "__MODEL_ORIGIN__/v1",
		models: [{
			id: "fixture-model", name: "Fixture OAuth Model", api: "openai-completions",
			reasoning: false, input: ["text"], cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
			contextWindow: 32768, maxTokens: 1024,
		}],
		oauth: {
			name: "Fixture Loopback Login",
			async login({ onAuth }) {
				const issuer = "__ISSUER_ORIGIN__";
				const state = randomBytes(24).toString("base64url");
				const verifier = randomBytes(32).toString("base64url");
				const challenge = createHash("sha256").update(verifier).digest("base64url");
				const callback = Promise.withResolvers<string>();
				const redirect = "http://127.0.0.1:__CALLBACK_PORT__/omp-fixture-callback";
				const server = Bun.serve({ hostname: "127.0.0.1", port: __CALLBACK_PORT__, fetch(request) {
					const url = new URL(request.url);
					const code = url.searchParams.get("code");
					if (url.pathname !== "/omp-fixture-callback" || url.searchParams.get("state") !== state || !code) {
						return new Response("Invalid callback", { status: 400 });
					}
					callback.resolve(code);
					return new Response("Fixture authorized");
				} });
				const timeout = setTimeout(() => callback.reject(new Error("Fixture callback timed out")), 12000);
				try {
					const authorization = new URLSearchParams({ client_id: "omp-oauth-fixture", redirect_uri: redirect,
						response_type: "code", scope: "fixture:read", code_challenge_method: "S256", code_challenge: challenge, state });
					onAuth({ url: `${issuer}/authorize?${authorization}` });
					const code = await callback.promise;
					const response = await fetch(`${issuer}/token`, { method: "POST", signal: AbortSignal.timeout(4000),
						body: new URLSearchParams({ grant_type: "authorization_code", client_id: "omp-oauth-fixture",
							redirect_uri: redirect, code, code_verifier: verifier }) });
					if (!response.ok) throw new Error(`Fixture token exchange failed (${response.status})`);
					const grant = await response.json();
					return { access: grant.access_token, refresh: "fixture-unused", expires: Date.now() + 3600000 };
				} finally {
					clearTimeout(timeout);
					server.stop(true);
				}
			},
			getApiKey: credentials => credentials.access,
		},
	});
}
