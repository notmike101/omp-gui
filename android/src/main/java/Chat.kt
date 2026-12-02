package dev.omp.lan

import android.net.Uri
import androidx.activity.ComponentActivity
import androidx.activity.compose.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.*
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.*
import org.json.*

import androidx.compose.foundation.lazy.*
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.graphics.toArgb
import android.widget.TextView
import io.noties.markwon.Markwon
import org.jsoup.Jsoup

@Composable fun Chat(d:Desk) {
    val peer=d.api
    val route=d.route
    var page by remember {mutableStateOf(obj())}
    val messages=remember {mutableStateListOf<JSONObject>()}
    var result by remember {mutableStateOf("")}
    var reload by remember {mutableIntStateOf(0)}
    val list=rememberLazyListState()
    LaunchedEffect(reload) {
        var after="0"
        var epoch=""
        var restore=true
        var request=""
        var next=""
        val snapshot=mutableListOf<JSONObject>()
        while(isActive) {
            try {
                val filter=if(epoch.isEmpty()) "" else "&epoch=$epoch"
                val p=peer.call("$route/events?after=$after$filter")
                val attached=p.optBoolean("attached")
                if(epoch!=p.s("epoch") || p.optBoolean("gap") || page.optBoolean("attached")!=attached) {
                    messages.clear()
                    request=""
                    restore=true
                }
                page=p
                epoch=p.s("epoch")
                after=p.s("cursor")
                for(row in p.rows("events")) {
                    val event=row.getJSONObject("event")
                    val type=event.s("type")
                    val command=event.s("command")
                    val data=event.optJSONObject("data")
                    when {
                        type in listOf("message_start","message_update","message_end") -> {
                            val m=event.optJSONObject("message")?:continue
                            if(type!="message_start" && messages.lastOrNull()?.s("role")==m.s("role"))
                                messages.removeAt(messages.lastIndex)
                            messages.add(m)
                        }
                        type=="session_settled" || command=="navigate_tree" -> restore=true
                        request.isNotEmpty() && event.s("id")=="view-history:$request" -> {
                            request=""
                            if(data==null || !event.optBoolean("success",true)) restore=true
                            else {
                                snapshot.addAll(data.rows("messages"))
                                next=data.s("nextCursor")
                                if(next.isEmpty()) {
                                    messages.clear()
                                    messages.addAll(snapshot)
                                }
                            }
                        }
                        type in listOf("queue_update","subagent_progress","subagent_lifecycle") ||
                            command.contains("subagent") || command in listOf("mcp_check","get_tree","get_entries","get_available_models") -> result=event.toString(2)
                        event.s("error").isNotEmpty() -> result="OMP · "+event.s("error")
                    }
                }
                if(restore) {
                    snapshot.clear()
                    next=""
                    request=""
                    if(!attached && p.optBoolean("has_saved_history")) {
                        do {
                            val saved=peer.call("$route/saved-history",obj("limit" to 128,"cursor" to next.ifEmpty{null}))
                            snapshot.addAll(saved.rows("messages"))
                            next=saved.s("nextCursor")
                        } while(next.isNotEmpty())
                        messages.clear()
                        messages.addAll(snapshot)
                    }
                }
                if(attached && (restore || next.isNotEmpty()) && request.isEmpty()) {
                    request=id()
                    peer.call("$route/history-page",obj("id" to request,"limit" to 128,"cursor" to next.ifEmpty{null}))
                }
                restore=false
            } catch(e:Exception) {
                if(d.host===peer)d.network=d.explain(e)
                restore=true
                delay(1500)
            }
            delay(450)
        }
    }
    val pending=page.rows("pending")
    val allowed=d.can("session_actions") && page.has("attached") && page.s("execution_block").isEmpty() && !d.session.optBoolean("archived")
    var controls by remember{mutableStateOf(false)}
    val context=LocalContext.current
    val markdown=remember{Markwon.create(context)}
    val color=MaterialTheme.colorScheme.onSurface
    var mode by remember{mutableStateOf("prompt")}
    var image by remember{mutableStateOf<JSONObject?>(null)}
    val attach=rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.GetContent()){uri->
        if(uri!=null)d.run {
            val resolver=context.contentResolver
            val bytes=withContext(Dispatchers.IO){
                resolver.openInputStream(uri)!!.use { stream ->
                    val buffer=ByteArray(680*1024+1)
                    var n=0
                    while(n<buffer.size){
                        val count=stream.read(buffer,n,buffer.size-n)
                        if(count<0)break
                        n+=count
                    }
                    if(n==buffer.size)throw Failure(413,"Choose an image up to 680 KiB.")
                    buffer.copyOf(n)
                }
            }
            image=obj("type" to "image","mimeType" to resolver.getType(uri),"data" to java.util.Base64.getEncoder().encodeToString(bytes))
        }
    }
    LaunchedEffect(messages.size,pending.size) {
        if(messages.isNotEmpty() || pending.isNotEmpty())list.scrollToItem(messages.size+1)
    }
    LazyColumn(state=list,verticalArrangement=Arrangement.spacedBy(10.dp)) {
        item{Text("OMP transcript",style=MaterialTheme.typography.titleMedium)}
        items(messages){m->
            val body=remember(m){
                m.rows("content").joinToString("\n"){part->
                    when(part.s("type")){
                        "image" -> "[Image]"
                        "thinking" -> part.s("thinking")
                        "text" -> part.s("text")
                        else -> part.toString(2)
                    }
                }.ifEmpty{m.s("content").ifEmpty{m.s("files")}}+"\n"+m.s("errorMessage")
            }
            Text(m.s("role")+" "+m.s("toolName"),color=MaterialTheme.colorScheme.primary)
            AndroidView(factory={TextView(it).apply{setTextIsSelectable(true);textSize=16f}},update={
                it.setTextColor(color.toArgb())
                if(it.tag!=body){
                    it.tag=body
                    if(m.s("role")=="assistant" && body.length<131072)
                        it.text=markdown.toMarkdown(body)
                    else it.text=body
                }
            })
        }
        item(key="compose") {
            Text(listOf(page.s("status"),page.s("execution_block"),page.s("interruption_reason")).joinToString(" "))
            pending.forEach{key(it.s("id")){DialogFields(d,it,allowed)}}
            if(allowed) {
                Field("Message",d.draft){d.draft=it}
                Bar {
                    Button({
                        val message=d.draft
                        if(message.isNotBlank())d.run {
                            val body=obj("message" to message)
                            image?.let{body.put("images",JSONArray().put(it))}
                            d.action(mode,body)
                            if(d.draft==message)d.draft=""
                            image=null
                        }
                    },enabled=!d.busy && d.draft.isNotBlank()){Text("Send")}
                    val modes=listOf("prompt","steer","follow_up")
                    Pick(mode,modes){mode=modes[it]}
                    TextButton({if(image==null)attach.launch("image/*") else image=null}){Text(if(image==null)"Image" else "Remove image")}
                }
            }
            Bar {
                TextButton({reload++}){Text("History")}
                if(allowed){
                    TextButton({controls=!controls}){Text("Controls")}
                    TextButton({d.run{d.action("abort")}},enabled=page.optBoolean("attached")){Text("Stop")}
                }
            }
            if(controls && allowed) Controls(d)
            if(result.isNotEmpty())Read(result)
        }
    }
}

@Composable fun Controls(d:Desk) {
    val operations=listOf("get_state","detach","resume","abort_and_deliver_queue","remove_queued_message","promote_queued_message",
        "get_available_models","set_model","set_thinking_level","set_session_name","get_entries","get_tree","fork","navigate_tree",
        "mcp_check","get_subagents","get_subagent_messages","steer_subagent","cancel_subagent")
    var op by remember{mutableStateOf(operations.first())}
    Pick(if(op=="get_state")"Attach / state" else op,operations){op=operations[it]}
    val fields=when(op){
        "set_model"->"provider modelId"
        "set_thinking_level"->"level"
        "set_session_name"->"name"
        "mcp_check"->"server"
        "remove_queued_message"->"queue message"
        "promote_queued_message"->"message"
        "steer_subagent"->"subagentId message"
        "cancel_subagent","get_subagent_messages"->"subagentId"
        "navigate_tree","fork"->"entryId"
        else->""
    }
    val data=remember(op){mutableStateMapOf<String,String>()}
    if(fields.isNotEmpty())fields.split(" ").forEach{Field(it,data[it].orEmpty()){v->data[it]=v}}
    Button({d.run{
        if(op=="detach")d.api.call("${d.route}/detach",obj()) else d.action(op,JSONObject(data.toMap()))
    }}){Text("Run $op")}
}

@Composable fun DialogFields(d:Desk,p:JSONObject,allowed:Boolean) {
    Text(p.s("title")+" "+p.s("message"),style=MaterialTheme.typography.titleMedium)
    if(!allowed)return
    var sent by remember{mutableStateOf(false)}
    fun reply(body:JSONObject)=d.run {
        if(!sent){
            d.action("extension_ui_response",body.put("id",p.s("id")))
            sent=true
        }
    }
    val values=remember{mutableStateMapOf<String,String>()}
    val answers=remember{mutableStateMapOf<String,List<String>>()}
    var value by remember{mutableStateOf(p.s("prefill"))}
    val method=p.s("method")
    when(method){
        "confirm" -> TextButton({reply(obj("confirmed" to false))}){Text("Decline")}
        "select" -> {
            val choices=p.rows("options").map{it.s("label")}
            Pick(value.ifEmpty{"Choose"},choices){value=choices[it]}
        }
        "ask" -> p.rows("questions").forEach{q->
            val key=q.s("id")
            Text(q.s("question"))
            q.rows("options").forEach{
                val label=it.s("label")
                val selected=answers[key].orEmpty()
                Row{
                    Checkbox(label in selected,{checked->
                        answers[key]=if(!checked)selected-label else if(q.optBoolean("multi"))selected+label else listOf(label)
                    })
                    Text(label)
                }
            }
        }
        "form" -> {
            val form=remember{Jsoup.parse(p.s("html"))}
            Text(form.text())
            form.select("input[name],textarea[name],select[name]").forEach{field->
                val name=field.attr("name")
                val choices=field.select("option").map{it.attr("value").ifEmpty{it.text()}}
                val current=values.getOrPut(name){field.`val`().ifEmpty{choices.firstOrNull().orEmpty()}}
                if(choices.isEmpty())Field(name,current,field.attr("type")=="password"){values[name]=it}
                else Pick("$name · $current",choices){values[name]=choices[it]}
            }
        }
        else -> Field(p.s("placeholder").ifEmpty{"Response"},value,p.optBoolean("secret")){value=it}
    }
    Bar{
        Button({reply(when(method){
            "confirm"->obj("confirmed" to true)
            "form"->obj("data" to JSONObject(values.toMap()))
            "ask"->obj("answers" to JSONArray(p.rows("questions").map{obj("id" to it.s("id"),"selectedOptions" to JSONArray(answers[it.s("id")].orEmpty()))}))
            else->obj("value" to value)
        })},enabled=!sent && !d.busy){Text("Reply")}
        TextButton({reply(obj("cancelled" to true))}){Text("Cancel")}
    }
}
