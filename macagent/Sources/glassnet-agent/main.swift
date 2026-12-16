import Foundation
import GlassNetAgentCore

// The CLI is in GlassNetAgentCore so its parsing and dispatch are unit-tested. This file only runs it.
let status = await runCLI(CommandLine.arguments)
exit(status)
