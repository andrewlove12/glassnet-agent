import Foundation
import Security

/// The code requirement the installed agent must meet: an Apple-anchored signature from GlassNet's team (LN378HK5HF).
public let agentCodeRequirement = "anchor apple generic and certificate leaf[subject.OU] = \"LN378HK5HF\""

/// What the signature check found for one file.
public enum SignatureDecision: Equatable, Sendable {
    case signedOK
    /// No code signature at all.
    case unsigned
    /// Signed, but not by the GlassNet team (or the requirement otherwise fails).
    case teamMismatch
    /// Signed by the team, but without the hardened runtime.
    case noRuntime
    /// Any other failure of the check (damaged signature, unreadable file, ...). Carries the OSStatus.
    case invalid(OSStatus)
}

/// The pure decision. `validity` is the status of SecStaticCodeCheckValidity with `agentCodeRequirement`;
/// `hasHardenedRuntime` is read from the signing information. Kept free of Security calls so it can be tested with
/// injected results.
public func signatureDecision(validity: OSStatus, hasHardenedRuntime: Bool) -> SignatureDecision {
    switch validity {
    case errSecSuccess:
        return hasHardenedRuntime ? .signedOK : .noRuntime
    case errSecCSUnsigned:
        return .unsigned
    case errSecCSReqFailed:
        return .teamMismatch
    default:
        return .invalid(validity)
    }
}

/// kSecCodeSignatureRuntime (CSCommon.h, 0x10000) is not exported to Swift, so the bit is spelled out here. Bit 16 of the
/// code signature flags marks the hardened runtime.
let codeSignatureRuntimeBit: UInt32 = 0x10000

/// Whether the hardened runtime bit is set in the code signature flags from SecCodeCopySigningInformation.
public func hasHardenedRuntime(signatureFlags: UInt32) -> Bool {
    signatureFlags & codeSignatureRuntimeBit != 0
}

/// The message for a decision that stops the install. nil when the copy is acceptable.
public func signatureRefusal(_ decision: SignatureDecision, path: String) -> String? {
    switch decision {
    case .signedOK:
        return nil
    case .unsigned:
        return "\(path) is not code-signed. Refusing to run it as root; the copy was deleted. Install a signed build."
    case .teamMismatch:
        return "\(path) is not signed by GlassNet's team (LN378HK5HF). Refusing to run it as root; the copy was deleted."
    case .noRuntime:
        return "\(path) is signed but has no hardened runtime. Refusing to run it as root; the copy was deleted."
    case .invalid(let status):
        return "\(path) failed the signature check (OSStatus \(status)). Refusing to run it as root; the copy was deleted."
    }
}

/// Runs the Security checks on the file at `path` and returns the decision.
public func installedSignatureDecision(at path: String) throws -> SignatureDecision {
    var staticCode: SecStaticCode?
    let createStatus = SecStaticCodeCreateWithPath(URL(fileURLWithPath: path) as CFURL, SecCSFlags(), &staticCode)
    guard createStatus == errSecSuccess, let code = staticCode else {
        return .invalid(createStatus)
    }
    var requirement: SecRequirement?
    let requirementStatus = SecRequirementCreateWithString(agentCodeRequirement as CFString, SecCSFlags(), &requirement)
    guard requirementStatus == errSecSuccess, let requirement else {
        throw AgentError("cannot build the code requirement (OSStatus \(requirementStatus))")
    }
    let validity = SecStaticCodeCheckValidity(code, SecCSFlags(rawValue: UInt32(kSecCSStrictValidate)), requirement)
    var info: CFDictionary?
    let infoStatus = SecCodeCopySigningInformation(code, SecCSFlags(rawValue: UInt32(kSecCSSigningInformation)), &info)
    var flags: UInt32 = 0
    if infoStatus == errSecSuccess, let dict = info as? [String: Any],
       let number = dict[kSecCodeInfoFlags as String] as? NSNumber {
        flags = number.uint32Value
    }
    return signatureDecision(validity: validity, hasHardenedRuntime: hasHardenedRuntime(signatureFlags: flags))
}
