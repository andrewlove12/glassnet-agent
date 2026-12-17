import Foundation

/// The root shell command behind the menu's Install button. The bundled CLI sits in the app bundle, which the user can
/// write to, so root never runs it in place. In one root command: copy it to a new root-owned folder (mktemp -d makes
/// it 0700), check the copy's code signature against the GlassNet team (LN378HK5HF), and run the copy only if that
/// check passes. The folder is removed afterwards, whatever happened.
public func rootInstallCommand(bundledCLI: String) -> String {
    let check = "/usr/bin/codesign --verify --strict "
        + "-R='anchor apple generic and certificate leaf[subject.OU] = \"LN378HK5HF\"' \"$t\""
    return [
        "d=$(/usr/bin/mktemp -d /private/tmp/glassnet-install.XXXXXX) && t=\"$d/glassnet-agent\"",
        "&& /bin/cp \(shellQuoteForInstall(bundledCLI)) \"$t\" && /bin/chmod 0700 \"$t\"",
        "&& { \(check) || { echo 'GlassNet Agent: the copy did not pass the signature check; nothing was run.' >&2; false; }; }",
        "&& \"$t\" install",
        "; rc=$?; if [ -n \"$d\" ]; then /bin/rm -rf \"$d\"; fi; exit $rc",
    ].joined(separator: " ")
}

/// Quotes one argument for /bin/sh (single quotes, with embedded quotes escaped).
func shellQuoteForInstall(_ s: String) -> String {
    "'" + s.replacingOccurrences(of: "'", with: "'\\''") + "'"
}
