// The Umbara Luau debugger: the editor (or a game) speaks the Debug Adapter Protocol itself,
// on a TCP port; this only tells Visual Studio Code where.
const vscode = require("vscode");

exports.activate = function (context) {
    context.subscriptions.push(
        vscode.debug.registerDebugAdapterDescriptorFactory("umbara", {
            createDebugAdapterDescriptor(session) {
                const c = session.configuration;
                return new vscode.DebugAdapterServer(c.port || 21110, c.host || "127.0.0.1");
            },
        })
    );
};

exports.deactivate = function () {};
