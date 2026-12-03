package dev.omp.lan

import android.net.Uri
import androidx.activity.compose.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.text.input.*
import kotlinx.coroutines.*
import org.json.*

@Composable
fun Manage(d: Desk) {
    val areas =
        listOf(
            "Diagnostics",
            "OMP updates",
            "Providers",
            "Accounts",
            "Inventory",
            "Resources",
            "Settings & roles",
            "MCP",
            "Plugins",
        )
    var area by remember { mutableStateOf(areas.first()) }
    Pick(area, areas) { if (!d.busy) area = areas[it] }
    key(area) {
        var result by remember { mutableStateOf(obj()) }
        val fields = remember { mutableStateMapOf<String, String>() }
        val api = d.api
        val path = d.root.s("path")
        val env = d.root.s("environment").ifBlank { "windows" }
        val management = d.base + "/management"
        val check = "?root_path=" + Uri.encode(path) + "&root_environment=" + Uri.encode(env)
        val target = "?workspace_id=" + d.workspace.s("id") + "&root_id=" + d.root.s("id")
        @Composable
        fun entry(name: String, secret: Boolean = false): String {
            val value = fields[name].orEmpty()
            Field(name, value, secret) { fields[name] = it }
            return value
        }
        @Composable
        fun choice(name: String, options: String): String {
            val list = options.split(" ")
            val value = fields[name] ?: list.first()
            Pick(value, list) { fields[name] = list[it] }
            return value
        }
        fun body() = d.ids().put("confirmed", true)
        when (area) {
            "Diagnostics" ->
                Column {
                    listOf(
                            "Host capabilities" to "hello",
                            "Installed engine" to "engine",
                            "Latest engine change" to "engine/change",
                        )
                        .forEach { (label, path) ->
                            ListRow(label) { d.run { result = api.call(path) } }
                        }
                    if (d.can("terminal")) {
                        TextButton({ d.run { result = api.call("shutdown", obj()) } }) {
                            Text("Preview shutdown")
                        }
                        if (result.has("affected") && result.isNull("engine_change"))
                            Confirm(d, "Shut down Windows host", result.toString(2)) {
                                fun ids(field: String) =
                                    JSONArray(result.rows(field).map { it.s("id") })
                                result =
                                    api.call(
                                        "shutdown",
                                        obj(
                                            "confirmed" to true,
                                            "sessions" to ids("affected"),
                                            "terminals" to ids("terminals"),
                                        ),
                                    )
                                if (result.optBoolean("stopping")) d.clear("Host stopped.")
                            }
                    }
                }
            "OMP updates" -> {
                Button({ d.run { result = api.call("engine/releases$target") } }) {
                    Text("Check releases")
                }
                if (result.has("pinned")) {
                    val bun = result.optJSONObject("bun_update")
                    val choices =
                        listOf("install", "rollback") +
                            (if (bun != null) listOf("bun-update") else emptyList()) +
                            (if (d.can("terminal")) listOf("path") else emptyList())
                    val op = choice("operation", choices.joinToString(" "))
                    val binary = if (op == "path") entry("Executable") else ""
                    Confirm(
                        d,
                        "Apply $op",
                        "Windows host · " +
                            result.s("pinned") +
                            " " +
                            binary +
                            " " +
                            (bun?.s("path") ?: ""),
                    ) {
                        val payload = body().put("request_id", id())
                        if (op == "bun-update") payload.put("confirmation", bun!!.s("confirmation"))
                        if (op == "path") payload.put("path", binary)
                        result = obj()
                        result = api.call("engine/$op", payload)
                    }
                }
            }
            "Providers" -> {
                Button({ d.run { result = api.call("providers$target") } }) {
                    Text("Model catalog")
                }
                val models = result.rows("models").map { it.s("selector") }
                if (models.isNotEmpty()) {
                    val model = fields["model"] ?: models.first()
                    Pick(model, models) { fields["model"] = models[it] }
                    Confirm(d, "Test model", model) {
                        result = api.call("providers/check", body().put("model", model))
                    }
                }
                val url = entry("Base URL")
                val auth = choice("auth", "API-key No-auth")
                val token = if (auth == "API-key") entry("API key", true) else ""
                val discovery = choice("discovery", "Discover Fixed")
                val model = entry("Model ID")
                if (model.isNotBlank()) {
                    entry("Context window")
                    entry("Max tokens")
                }
                Confirm(d, "Save custom provider", "User · $url · $auth · $model") {
                    val payload =
                        body()
                            .put("base_url", url)
                            .put("no_auth", auth == "No-auth")
                            .put("discover_models", discovery == "Discover")
                    if (token.isNotEmpty()) payload.put("api_key", token)
                    if (model.isNotBlank())
                        payload
                            .put("model_id", model)
                            .put("context_window", fields["Context window"]!!.toInt())
                            .put("max_tokens", fields["Max tokens"]!!.toInt())
                    result = api.call("providers/custom", payload)
                    fields.clear()
                }
                Confirm(d, "Remove custom provider", "User profile") {
                    result = api.call("providers/custom", body(), "DELETE")
                }
            }
            "Accounts" -> {
                val provider = entry("Provider")
                var reviewed by remember { mutableStateOf("") }
                val route = "providers/accounts"
                Bar {
                    TextButton({
                        d.run { result = api.call(route, d.ids().put("action", "providers")) }
                    }) {
                        Text("Discover")
                    }
                    Button({
                        d.run {
                            result =
                                api.call(
                                    route,
                                    d.ids().put("action", "list").put("provider", provider),
                                )
                            reviewed = provider
                        }
                    }) {
                        Text("List accounts")
                    }
                }
                if (reviewed == provider)
                    result.rows("accounts").forEach { account ->
                        Confirm(
                            d,
                            "Remove " + account.s("label"),
                            "User · $provider · " + account.s("credentialId"),
                        ) {
                            result = obj()
                            result =
                                api.call(
                                    route,
                                    body()
                                        .put("action", "remove")
                                        .put("provider", provider)
                                        .put("credential_id", account.getLong("credentialId"))
                                        .put("revision", account.s("revision"))
                                        .put("expected_path", path)
                                        .put("expected_environment", env),
                                )
                        }
                    }
            }
            "Inventory" -> {
                Button({ d.run { result = api.call(management) } }) { Text("Inspect") }
                val section = choice("section", "skills plugins resources mcp settings warnings")
                val query = entry("Filter lines")
                val value = result.opt(section)
                val text =
                    when (value) {
                        is JSONObject -> value.toString(2)
                        is JSONArray -> value.toString(2)
                        else -> ""
                    }
                Read(text.lines().filter { it.contains(query, true) }.joinToString("\n"))
            }
            else -> {
                val scope = choice("scope", "project user")
                val kind =
                    choice(
                        "kind",
                        when (area) {
                            "Plugins" ->
                                "install uninstall upgrade enable disable link marketplace_add marketplace_remove marketplace_update"
                            "Resources" ->
                                "template skill agent extension rule hook_pre hook_post command instructions context sticky_rules system_prompt system_template"
                            "MCP" -> "mcp mcp_disabled mcp_enabled"
                            else -> "setting role"
                        },
                    )
                val name = entry("Name")
                val detail = "$scope · $kind · $name"
                fun change() = obj("confirmed" to true, "scope" to scope)
                when (area) {
                    "Plugins" ->
                        Confirm(d, kind, detail) {
                            result =
                                api.call(
                                    "$management/plugin$check",
                                    change().put("action", kind).put("target", name),
                                )
                        }
                    "Resources" ->
                        key(scope, kind, name) {
                            var revision by remember { mutableStateOf("") }
                            var content by remember { mutableStateOf("") }
                            Button({
                                d.run {
                                    val row =
                                        api.call(
                                            "$management?scope=$scope&kind=$kind&name=" +
                                                Uri.encode(name)
                                        )
                                    content = row.s("content")
                                    revision = row.s("revision")
                                }
                            }) {
                                Text("Open resource")
                            }
                            Field("Content", content) { content = it }
                            val actions =
                                if (revision.isEmpty()) listOf("Create")
                                else listOf("Save", "Delete")
                            Bar {
                                actions.forEach { op ->
                                    Confirm(d, op, detail) {
                                        val payload =
                                            change()
                                                .put("name", name)
                                                .put("kind", kind)
                                                .put(
                                                    "content",
                                                    if (op == "Delete") JSONObject.NULL else content,
                                                )
                                        if (revision.isNotEmpty()) payload.put("revision", revision)
                                        result = api.call("$management/resource$check", payload)
                                        revision = result.s("revision")
                                        if (op == "Delete") content = ""
                                    }
                                }
                            }
                        }
                    else -> {
                        val value = entry(if (kind == "role") "Provider/model" else "JSON value")
                        Bar {
                            listOf("Apply", "Remove override").forEach { op ->
                                Confirm(d, op, detail) {
                                    val payload = change().put("key", name).put("kind", kind)
                                    if (op == "Apply")
                                        payload.put(
                                            "value",
                                            if (kind == "role") value
                                            else JSONTokener(value).nextValue(),
                                        )
                                    result = api.call("$management/config$check", payload)
                                }
                            }
                        }
                    }
                }
            }
        }
        if (area != "Inventory" && result.length() > 0) Read(result.toString(2))
    }
}
