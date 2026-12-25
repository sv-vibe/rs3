// node conformance/composer.mjs <web repo> > /tmp/menus.json
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const repo = process.argv[2];
const web = `${repo}/apps/web`;
const { createServer } = await import(pathToFileURL(createRequire(`${web}/package.json`).resolve("vite")).href);
const server = await createServer({
  root: web, configFile: false, logLevel: "error", appType: "custom", server: { middlewareMode: true, ws: false, watch: null }, optimizeDeps: { noDiscovery: true },
  resolve: { alias: { "~": `${web}/src` } },
});
const load = (path) => server.ssrLoadModule(path);
const shared = (name) => load(`${repo}/packages/shared/src/${name}.ts`);
const client = (name) => load(`${repo}/packages/client-runtime/src/${name}.ts`);
const chat = (name) => load(`${web}/src/components/chat/${name}.ts`);
const {detectComposerTrigger,parseSideChatCommand} = await shared("composerTrigger");
const {rankComposerModelMentions} = await client("composerModelMentions");
const {matchComposerProjectItems,matchComposerThreadItems} = await client("composerThreadItems");
const {searchProviderSkills} = await load(`${web}/src/providerSkillSearch.ts`);
const {searchSlashCommandItems,slashCommandItemsForPromptPosition} = await chat("composerSlashCommandSearch");
const {getProviderSlashCommandsForSlashMenu,getProviderSkillsForSlashMenu} = await client("providerSkills");
const {filterComposerPullRequestMatches,withLinkedComposerPullRequestsFirst} = await shared("composerPullRequestMatches");
const {matchesPullRequestQuery,rankPullRequestMatches} = await load(`${web}/src/components/pullRequest/pullRequestList.logic.ts`);
const {matchInlineSkills} = await shared("inlineSkills");
const {collectComposerInlineTokens} = await shared("composerInlineTokens");
const inline=[];
for(const prefix of ["","word ","请用，","(","**","word"]) for(const name of ["menu-demo","build:work","5","3tn","1m","22test","sample","test_A"]) for(const ending of [""," ",". ",":","**","，"]) {
 const text=prefix+"$"+name+ending;
 const ranges = entries => [...entries].map(({start,end})=>[Buffer.byteLength(text.slice(0,start)),Buffer.byteLength(text.slice(0,end))]);
 inline.push([text,ranges(matchInlineSkills(text,[{name}])),ranges(collectComposerInlineTokens(text).filter(t=>t.type==="skill"))]);
}
const triggers=[];
for(const prefix of ["","word ","请用，","(","@abc","$x","foo(","【","@a，","a/"]) for(const mark of ["/","@","#","$",":","€"]) for(const q of ["","foo","a.ts:2-3","12","5+tax","1,000.5","3tn","src/a","12/month","a)","a:b","-a","é","a，@m","foo，$bar","_"]) {
 const text=prefix+mark+q;
 for(const cursor of [text.length,prefix.length+1]) {
 const t=detectComposerTrigger(text,cursor);
 triggers.push([text,Buffer.byteLength(text.slice(0,cursor)),t&&[t.kind,t.query,Buffer.byteLength(text.slice(0,t.rangeStart))]]);
 }
}
const side=["/btw /btw x"," /side now","/btw\n/btw c","/side","/btwx","/SIDE /btw"].map(t=>[t,parseSideChatCommand(t)?.prompt??null]);
const names=["build","build-tools","review","agent","résumé","resume","task","agent-review","refactor","rust","changelog","local","test","local-preview"];
const models=names.map((name,i)=>({name,slug:"local/"+name,subProvider:i%2?"Rust":"Test",isCustom:false,driverKind:"local",providerDisplayName:"Local Demo"}));
const skills=names.map((name,i)=>({name,path:name,enabled:i!==4,description:names[(i+2)%names.length],scope:"project",displayName:i%2?"My "+name:name}));
const commands=names.map((name,i)=>({name:i%3?"run-"+name:name,description:names[(i+1)%names.length]}));
const projects=names.map((title,i)=>({id:String(i),title,workspaceRoot:"/home/"+names[(i+3)%names.length],environmentId:"e"}));
const shells=names.map((title,i)=>({id:String(i),title,lineage:{},environmentId:"e",archivedAt:null}));
const entries=names.map((title,i)=>({title,number:i+10,projectId:"p",repository:"repo",host:"git",headBranch:"branch-"+title,baseBranch:"main",updatedAt:new Date(i*1000).toISOString(),state:"open",url:"https://git/repo/"+i,isDraft:false,createdAt:"",labels:[],additions:0,deletions:0,mergeability:"unknown",viewerReviewRequested:false,provider:"gitlab",projectTitle:"repo"}));
const linked=[entries[5],entries[2]];
const queries=["","l","re","ag","bu","bui","rev","rés","rt","sk","skill","skill:bu","project","local:rust","local-test","10","1","0012","main","repo",...names];
const results=queries.map((query,i)=>{
 const start=i%3!==0,show=i%4!==0;
 const slash=[{type:"slash-command",command:"model",description:"Switch response model for this thread"},...getProviderSlashCommandsForSlashMenu(commands,skills,"opencode",show).map(command=>({type:"provider-slash-command",provider:"opencode",command,description:command.description})),...getProviderSkillsForSlashMenu(skills,show).map(skill=>({type:"skill",provider:"opencode",skill}))];
 const keyOf=e=>String(e.number);
 const mr=/^\d*$/.test(query)?filterComposerPullRequestMatches({entries,linked,query,keyOf,projectId:"p",repository:"repo",limit:12}):withLinkedComposerPullRequestsFirst({matches:rankPullRequestMatches(entries.filter(e=>matchesPullRequestQuery(e,query)),query),linked,query,keyOf,limit:12});
 return {query,start,show,mr:mr.map(e=>e.number),skills:searchProviderSkills(skills,query).map(s=>s.name),slash:searchSlashCommandItems(slashCommandItemsForPromptPosition(slash,start),query).map(s=>s.skill?.name??s.command.name??s.command),
 models:rankComposerModelMentions(models,query,x=>x).map(m=>m.name),projects:matchComposerProjectItems({projects,environmentId:"e",query}).map(p=>p.label),
 threads:matchComposerThreadItems({shells,environmentId:"e",query,now:1000,excludeThreadId:null,threadOpens:{subject:s=>({title:s.title,id:s.id})}},()=>"Thread").map(t=>t.label)};
});
console.log(JSON.stringify({inline,triggers,side,names,models,skills,commands,projects,entries,results}));
await server.close();
process.exit(0);
