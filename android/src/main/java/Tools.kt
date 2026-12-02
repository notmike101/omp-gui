package dev.omp.lan

import android.net.Uri
import android.webkit.WebView
import androidx.activity.compose.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.*
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.*
import org.json.*

@Composable
fun Confirm(d: Desk, label: String, detail: String = "", task: suspend () -> Unit) {
    var open by remember { mutableStateOf(false) }
    OutlinedButton({ open = true }, enabled = !d.busy) { Text(label) }
    if (open)
        AlertDialog(
            onDismissRequest = { open = false },
            title = { Text(label) },
            text = {
                Text(d.target + "\n" + detail, Modifier.verticalScroll(rememberScrollState()))
            },
            confirmButton = {
                Button({
                    open = false
                    d.run(task)
                }) {
                    Text("Confirm")
                }
            },
            dismissButton = { TextButton({ open = false }) { Text("Cancel") } },
        )
}

@Composable
fun Tools(d: Desk) {
    key(d.tab) {
        Column(
            Modifier.verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            when (d.tab) {
                "Files",
                "Review" -> Browse(d)
                "Worktrees" -> Worktrees(d)
                "Terminal" -> Terminal(d)
                "Manage" -> Manage(d)
            }
        }
    }
}

@Composable
fun Worktrees(d: Desk) {
    var rows by remember { mutableStateOf(emptyList<JSONObject>()) }
    suspend fun refresh() {
        rows = d.api.call("worktrees").rows().filter { it.s("workspace_id") == d.workspace.s("id") }
    }
    LaunchedEffect(Unit) { d.run { refresh() } }
    TextButton({ d.run { refresh() } }) { Text("Refresh") }
    if (d.can("review_write"))
        Confirm(d, "Create worktree") {
            d.api.call("${d.base}/worktrees", obj("id" to id()))
            d.refresh()
            refresh()
        }
    rows.forEach { row ->
        key(row.s("id")) {
            Text(row.s("branch") + " · " + row.s("path"))
            if (d.can("review_write")) {
                val path = "worktrees/" + row.s("id") + "/cleanup"
                var preview by remember { mutableStateOf(obj()) }
                TextButton({ d.run { preview = d.api.call(path, obj()) } }) {
                    Text("Preview removal")
                }
                if (
                    preview.s("confirmation").isNotEmpty() &&
                        preview.optJSONObject("worktree")?.s("id") == row.s("id")
                )
                    Confirm(d, "Remove checkout", preview.s("worktree")) {
                        d.api.call(path, obj("confirmation" to preview.s("confirmation")))
                        d.refresh()
                        refresh()
                    }
            }
        }
    }
}

@Composable
fun Browse(d: Desk) {
    val git = d.tab == "Review"
    var data by remember { mutableStateOf(obj()) }
    var path by remember { mutableStateOf("") }
    var query by remember { mutableStateOf("") }
    val base = d.base + if (git) "/review" else "/files"
    fun load(target: String) =
        d.run {
            val suffix =
                if (target.isEmpty()) ""
                else (if (git) "/file" else "") + "?path=" + Uri.encode(target)
            data = d.api.call(base + suffix)
            path = target
        }
    LaunchedEffect(Unit) { load("") }
    Bar {
        TextButton({ load("") }) { Text(if (git) "Changes" else "Root") }
        if (path.isNotEmpty() && !git)
            TextButton({ load(path.substringBeforeLast('/', "")) }) { Text("Up") }
        TextButton({ load(path) }) { Text("Reload") }
    }
    Text(path.ifEmpty { data.s("branch") })
    if (data.optBoolean("truncated")) Text("Partial result")
    if (!git && path.isEmpty()) {
        Field("Search this root", query) { query = it }
        TextButton({ d.run { data = d.api.call("${d.base}/search?q=" + Uri.encode(query)) } }) {
            Text("Search")
        }
    }
    val entries = data.rows(if (git) "files" else "entries") + data.rows("matches")
    entries.forEach { row ->
        TextButton({ load(row.s("path")) }) {
            Text(row.s("path") + " " + row.s("index") + row.s("worktree") + " " + row.s("text"))
        }
    }
    if (!git) {
        if (data.has("omp_mention") && d.session.has("id") && d.can("session_actions"))
            Button({
                d.draft += " " + data.s("omp_mention") + " "
                d.tab = "Chat"
            }) {
                Text("Reference in message")
            }
        if (d.can("admin") && data.has("text"))
            Confirm(d, "Open on Windows", path) {
                d.api.call("${d.base}/editor", obj("path" to path, "line" to 1))
            }
        Read(data.s("text"))
    } else if (path.isNotEmpty()) {
        val file = data.optJSONObject("file") ?: return
        val status = file.s("index") + file.s("worktree")
        if (
            !status.contains("U") &&
                status !in listOf("AA", "DD") &&
                d.can("review_write") &&
                data.s("token").isNotEmpty()
        ) {
            val hunks = if (data.optBoolean("truncated")) emptyList() else data.rows("hunks")
            var index by remember(data) { mutableIntStateOf(0) }
            val labels = listOf("Whole file") + hunks.map { it.s("side") + " " + it.s("header") }
            Pick(labels[index], labels) { index = it }
            val hunk = hunks.getOrNull(index - 1)
            val work = hunk?.s("side") != "index" && file.s("worktree").isNotBlank()
            Bar {
                listOf(
                        "stage" to work,
                        "unstage" to
                            (hunk?.s("side") != "worktree" &&
                                file.s("index").trim() !in listOf("", "?")),
                        "discard" to
                            (work &&
                                !data.optBoolean("truncated") &&
                                file.s("worktree") in listOf("M", "D", "T") &&
                                !file.optBoolean("binary")),
                    )
                    .filter { it.second }
                    .forEach { (kind, _) ->
                        Confirm(d, kind, path + " · " + labels[index]) {
                            data =
                                d.api.call(
                                    base,
                                    obj(
                                        "path" to path,
                                        "token" to data.s("token"),
                                        "kind" to kind,
                                        "hunk" to hunk?.s("id"),
                                        "confirmed" to true,
                                    ),
                                )
                            path = ""
                        }
                    }
            }
        }
        Read("Working tree\n" + data.s("diff") + "\nIndex\n" + data.s("staged"))
    }
}

@Composable
fun Terminal(d: Desk) {
    var rows by remember { mutableStateOf(emptyList<JSONObject>()) }
    var selected by remember { mutableStateOf(obj()) }
    suspend fun refresh() {
        rows =
            d.api.call("terminals").rows().filter {
                it.s("root_id") == d.root.s("id") &&
                    (it.s("shell") != "omp-login" || d.can("admin"))
            }
    }
    LaunchedEffect(Unit) { d.run { refresh() } }
    Bar {
        Pick(
            "Existing",
            rows.map { it.s("shell") + " " + it.s("cwd") + " " + it.s("id").take(8) },
        ) {
            if (!d.busy) selected = rows[it]
        }
        TextButton({ d.run { refresh() } }) { Text("Refresh") }
    }
    val types =
        listOf("powershell", "omp") +
            (if (d.can("admin")) listOf("provider-login") else emptyList()) +
            (if (d.can("session_actions") && d.session.has("id")) listOf("resume") else emptyList())
    var type by remember { mutableStateOf(types.first()) }
    var provider by remember { mutableStateOf("") }
    if (type == "provider-login") Field("Provider", provider) { provider = it }
    Bar {
        Pick(type, types) { type = types[it] }
        Confirm(d, "Start", type + " " + provider) {
            val body = if (type == "resume") obj("session_id" to d.session.s("id")) else d.ids()
            body.put("id", id()).put("cols", 60).put("rows", 18)
            if (type == "provider-login" && provider.isNotBlank())
                body
                    .put("provider", provider)
                    .put("expected_path", d.root.s("path"))
                    .put("expected_environment", "windows")
            val special = type in listOf("resume", "provider-login")
            if (!special) body.put("shell", type)
            selected = d.api.call(if (special) "terminals/$type" else "terminals", body)
            refresh()
        }
    }
    if (!selected.has("id")) return
    key(selected.s("id")) {
        val peer = d.api
        val path = "terminals/" + selected.s("id")
        val context = LocalContext.current
        val view = remember {
            WebView(context).apply {
                settings.javaScriptEnabled = true
                settings.blockNetworkLoads = true
                settings.allowContentAccess = false
                settings.allowFileAccess = false
                settings.cacheMode = android.webkit.WebSettings.LOAD_NO_CACHE
                loadUrl("file:///android_asset/terminal.html")
            }
        }
        DisposableEffect(view) { onDispose { view.destroy() } }
        var exit by remember { mutableStateOf("") }
        var line by remember { mutableStateOf("") }
        Text(selected.s("shell") + " · " + selected.s("id").take(8) + " · " + selected.s("cwd"))
        AndroidView(factory = { view }, modifier = Modifier.fillMaxWidth().height(246.dp))
        suspend fun input(text: String) {
            peer.call("$path/input", obj("text" to text))
        }
        LaunchedEffect(view) {
            var cursor = 0L
            while (isActive && exit.isEmpty()) {
                try {
                    val p = peer.call("$path?after=$cursor")
                    val bytes = p.getJSONArray("bytes")
                    val drained = CompletableDeferred<String>()
                    view.evaluateJavascript(
                        "window.render && render($bytes,${p.optBoolean("gap")})"
                    ) {
                        drained.complete(it)
                    }
                    val reply = drained.await()
                    if (reply != "null") {
                        cursor = p.getLong("cursor")
                        val typed = JSONTokener(reply).nextValue().toString()
                        if (p.optBoolean("closed")) exit = p.s("exit_code")
                        else if (typed.isNotEmpty()) input(typed)
                    }
                } catch (e: Exception) {
                    if (peer === d.host) d.error = d.explain(e)
                    delay(1500)
                }
                delay(260)
            }
        }
        if (exit.isEmpty()) {
            Field("Terminal input", line, selected.s("shell") == "omp-login") { line = it }
            Bar {
                Button({
                    d.run {
                        input(line + "\r")
                        line = ""
                    }
                }) {
                    Text("Enter")
                }
                listOf(
                        "Ctrl C" to "\u0003",
                        "Tab" to "\t",
                        "Esc" to "\u001b",
                        "↑" to "\u001b[A",
                        "↓" to "\u001b[B",
                    )
                    .forEach { (label, text) ->
                        TextButton({ d.run { input(text) } }) { Text(label) }
                    }
            }
            Confirm(d, "Terminate", selected.s("id")) {
                peer.call("$path/terminate", obj("confirmed" to true))
            }
        } else {
            Text("Exited $exit")
            TextButton({
                d.run {
                    peer.call(path, null, "DELETE")
                    selected = obj()
                    refresh()
                }
            }) {
                Text("Remove terminal")
            }
        }
    }
}
