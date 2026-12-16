// swift-tools-version: 6.0
import PackageDescription

// GlassNet Agent for macOS. Same wire protocol and local security rules as agent/ (Rust).
// No third-party dependencies: arguments are parsed by hand and config.toml is read by a small TOML subset parser.
let package = Package(
    name: "macagent",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "glassnet-agent", targets: ["glassnet-agent"]),
    ],
    targets: [
        .target(name: "GlassNetAgentCore"),
        .executableTarget(name: "glassnet-agent", dependencies: ["GlassNetAgentCore"]),
        .testTarget(name: "GlassNetAgentCoreTests", dependencies: ["GlassNetAgentCore"]),
    ]
)
