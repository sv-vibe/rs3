//! The calls these pages make, as plain JSON: they show and send settings the way servers keep them.
use rs3_wire::Rpc;
use serde_json::Value;

macro_rules! calls {
    ($($name:ident = $tag:literal $($stream:literal)?),* $(,)?) => {$(
        pub struct $name;
        impl Rpc for $name {
            const TAG: &'static str = $tag;
            const STREAM: bool = false $(|| $stream)?;
            type Input = Value;
            type Output = Value;
            type Error = Value;
        }
    )*};
}

calls! {
    WatchConfig = "subscribeServerConfig" true,
    WatchAccess = "subscribeAuthAccess" true,
    UpdateSettings = "server.updateSettings",
    RefreshProviders = "server.refreshProviders",
    GeneratorModels = "server.listTextGeneratorModels",
    UpdateProvider = "server.updateProvider",
    UpsertKeybinding = "server.upsertKeybinding",
    RemoveKeybinding = "server.removeKeybinding",
    DiscoverSourceControl = "server.discoverSourceControl",
    RunCleanup = "server.runStorageCleanup",
    CleanupReport = "server.getStorageCleanupReport" true,
    DatabaseStorage = "server.getDatabaseStorage" true,
    ReclaimDatabase = "server.reclaimDatabaseSpace",
    Traces = "server.getTraceDiagnostics",
    Processes = "server.getProcessDiagnostics",
    History = "server.getProcessResourceHistory",
    HostResources = "server.getHostResources",
    SignalProcess = "server.signalProcess",
    CheckEndpoint = "server.checkOtlpEndpoint",
    ListTools = "tools.list",
    McpServers = "mcpGateway.servers",
    McpSignIn = "mcpGateway.signIn.start",
    McpSignInComplete = "mcpGateway.signIn.complete",
    McpSignOut = "mcpGateway.signOut",
    WatchTasks = "scheduledTasks.subscribe" true,
    UpsertTask = "scheduledTasks.upsert",
    EnableTask = "scheduledTasks.setEnabled",
    DeleteTask = "scheduledTasks.delete",
    RunTask = "scheduledTasks.runNow",
    RotateWebhook = "scheduledTasks.rotateWebhookToken",
    WebhookDeliveries = "scheduledTasks.listWebhookDeliveries",
    WebhookDelivery = "scheduledTasks.getWebhookDelivery",
    ReadFile = "projects.readFile",
    ChangeProject = "projects.mutate",
    ArchivedThreads = "orchestration.getArchivedShellSnapshot",
    WatchGroup = "nodeGroup.subscribe" true,
    CreateGroup = "nodeGroup.create",
    CheckNode = "nodeGroup.checkNode",
    AddNode = "nodeGroup.addNode",
    GroupKey = "nodeGroup.key",
    AuthorizeNode = "nodeGroup.authorize",
    SetNodeAddress = "nodeGroup.setAddress",
    RemoveNode = "nodeGroup.removeNode",
    LeaveGroup = "nodeGroup.leave",
    Dispatch = "orchestration.dispatchCommand",
}
