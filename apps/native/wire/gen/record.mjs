// Records real server output, one {tag, part, value} per line. usage: record.mjs <base> <out>
import fs from "node:fs";
const [base,out]=process.argv.slice(2);const pair=new URL(fs.readFileSync(base+"/bench-pair.txt","utf8"));
const token=new URLSearchParams(pair.hash.slice(1)).get("token");
const r=await fetch(pair.origin+"/oauth/token",{method:"POST",headers:{"content-type":"application/x-www-form-urlencoded"},body:new URLSearchParams({grant_type:"urn:ietf:params:oauth:grant-type:token-exchange",subject_token:token,subject_token_type:"urn:rs3:params:oauth:token-type:environment-bootstrap",requested_token_type:"urn:ietf:params:oauth:token-type:access_token",client_label:"m0"})});
if(r.ok)fs.writeFileSync(base+"/m0-token.txt",(await r.json()).access_token,{mode:0o600});
const access=fs.readFileSync(base+"/m0-token.txt","utf8");
const tk=await(await fetch(pair.origin+"/api/auth/websocket-ticket/rpc",{method:"POST",headers:{authorization:"Bearer "+access}})).json();
const ids=JSON.parse(fs.readFileSync(base+"/bench-threads.json"));const sink=fs.createWriteStream(out);const w=(tag,part,value)=>sink.write(JSON.stringify({tag,part,value})+"\n");
const ws=new WebSocket(pair.origin.replace("http","ws")+"/ws?orchestrationProtocol=2&frameParts=1&ackWindow=4&wsTicket="+encodeURIComponent(tk.ticket));
let n=0,part="";const open=new Map(),res={};const call=(tag,payload={})=>{const id=String(++n);open.set(id,tag);w(tag,"Input",payload);ws.send(JSON.stringify({_tag:"Request",id,tag,payload,headers:[]}));return id};
const full={acceptBoundedSnapshot:true,acceptDeferredWork:true,acceptDeferredTurns:true,acceptCompactTurnItems:true,acceptCompactIds:true,acceptPrunedOffWindowMessages:true,acceptDedupedBodies:true,acceptTextDeltas:true,acceptCompactItemBodies:true,requestCompletionMarker:true};
ws.onopen=()=>{call("orchestration.subscribeShell",{requestCompletionMarker:true});call("orchestration.subscribeShell",{requestCompletionMarker:true,acceptShellDeltas:true});
 for(const t of ["Bench long","Bench medium","Bench stream","Task 3: check the exported helpers"]){call("orchestration.subscribeThread",{threadId:ids[t],requestCompletionMarker:true,acceptBoundedSnapshot:true,acceptTextDeltas:true});call("orchestration.subscribeThread",{threadId:ids[t],...full})}
 for(const t of ["subscribeServerConfig","subscribeServerLifecycle","subscribeAuthAccess","subscribeTerminalMetadata","subscribeProjectClones","subscribeDiscoveredLocalServers","scheduledTasks.subscribe","server.getConfig","server.getSettings","server.getDatabaseStorage","server.getTraceDiagnostics","server.getProcessDiagnostics","server.getHostResources","server.getUsageSummary","server.discoverSourceControl","server.getStorageCleanupReport","tools.list","workspace.listFolders","issues.list","pullRequests.list"])call(t);
 const cwd=base+"/project";call("vcs.listRefs",{cwd});call("vcs.refreshStatus",{cwd});call("projects.listEntries",{cwd});call("projects.readFile",{cwd,relativePath:"README.md"});call("review.getDiffPreview",{cwd});call("projects.readFile",{cwd,relativePath:"missing.txt"});
 setTimeout(()=>call("orchestration.dispatchCommand",{type:"message.dispatch",createdBy:"user",creationSource:"web",commandId:crypto.randomUUID(),messageId:crypto.randomUUID(),threadId:ids["Bench stream"],text:"go",attachments:[],dispatchMode:{type:"start_immediately"}}),2500)};
ws.onmessage=e=>{let d=e.data;if(d[0]==="\u001e"){part+=d.slice(1);return}d=part+d;part="";for(const m of [JSON.parse(d)].flat()){const tag=open.get(m.requestId);
 if(m._tag==="Ping")ws.send('{"_tag":"Pong"}');
 if(m._tag==="Chunk"){for(const v of m.values)w(tag,"Output",v);(res[tag]??={}).chunks=(res[tag].chunks??0)+m.values.length;ws.send(JSON.stringify({_tag:"Ack",requestId:m.requestId}))}
 if(m._tag==="Exit"){const x=m.exit;if(x._tag==="Success"){if(x.value!==undefined)w(tag,"Output",x.value);(res[tag]??={}).ok=true}else{const f=[x.cause].flat().find(c=>c._tag==="Fail");if(f)w(tag,"Error",f.error);(res[tag]??={}).fail=JSON.stringify(x.cause).slice(0,140)}}}};
ws.onclose=e=>console.log("closed",e.code,e.reason);
setTimeout(()=>{console.log(res);sink.end(()=>process.exit())},22000);
