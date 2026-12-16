import XCTest
@testable import GlassNetAgentCore

final class LANAddressTests: XCTestCase {
    private func ip(_ s: String) -> IPAddr { IPAddr(text: s)! }

    private func policy(_ nets: [String], linkLocal: Bool = false) -> Policy {
        Policy(networks: nets.map { try! Cidr.parse($0) }, allowLinkLocal: linkLocal, allowCustomHTTP: false)
    }

    func testPrivateAndULAAreLAN() {
        for s in ["10.0.0.1", "10.255.255.255", "172.16.0.1", "172.31.255.254", "192.168.1.20", "fd00::1", "fc00::5",
                  "::ffff:192.168.1.9", "::ffff:10.0.0.1"] {
            XCTAssertTrue(lanClassOK(ip(s), allowLinkLocal: false), "\(s) should be LAN")
        }
    }

    func testPublicLoopbackCGNATAndMulticastAreNotLAN() {
        for s in ["8.8.8.8", "1.1.1.1", "172.15.0.1", "172.32.0.1", "192.169.0.1", "100.64.0.1", "127.0.0.1",
                  "0.0.0.0", "224.0.0.1", "::1", "2606:4700::1111", "::ffff:8.8.8.8", "ff02::1", "::ffff:127.0.0.1"] {
            XCTAssertFalse(lanClassOK(ip(s), allowLinkLocal: false), "\(s) should not be LAN")
        }
    }

    func testLinkLocalOnlyWithTheLocalSetting() {
        XCTAssertFalse(lanClassOK(ip("169.254.3.4"), allowLinkLocal: false))
        XCTAssertTrue(lanClassOK(ip("169.254.3.4"), allowLinkLocal: true))
        XCTAssertFalse(lanClassOK(ip("fe80::1"), allowLinkLocal: false))
        XCTAssertTrue(lanClassOK(ip("fe80::1"), allowLinkLocal: true))
        XCTAssertTrue(lanClassOK(ip("::ffff:169.254.3.4"), allowLinkLocal: true))
    }

    func testMetadataIsRefusedEvenWithLinkLocalAllowed() {
        for s in ["169.254.169.254", "169.254.170.2", "fd00:ec2::254", "fd00:ec2::23", "::ffff:169.254.169.254",
                  "::ffff:a9fe:a9fe"] {
            XCTAssertTrue(isMetadata(ip(s)), s)
            XCTAssertFalse(lanClassOK(ip(s), allowLinkLocal: true), "\(s) must never be LAN")
        }
        XCTAssertTrue(lanClassOK(ip("fd00::1"), allowLinkLocal: false), "other ULA space is fine")
        XCTAssertFalse(isMetadata(ip("169.254.10.10")))
    }

    func testMetadataInsideAllowListIsStillRefused() throws {
        let p = Policy(networks: [try Cidr.parse("169.254.0.0/16")], allowLinkLocal: true)
        XCTAssertThrowsError(try checkTarget(host: "169.254.169.254", port: 80, policy: p))
        XCTAssertThrowsError(try checkTarget(host: "::ffff:169.254.169.254", port: 80, policy: p))
    }

    func testCidrMasksAndContains() throws {
        let n = try Cidr.parse("192.168.1.7/24")
        XCTAssertEqual(n.description, "192.168.1.0/24")
        XCTAssertTrue(n.contains(ip("192.168.1.200")))
        XCTAssertFalse(n.contains(ip("192.168.2.1")))
        XCTAssertTrue(n.contains(ip("::ffff:192.168.1.5")), "IPv4-mapped input is checked as IPv4")
        XCTAssertFalse(n.contains(ip("fd00::1")))
        let v6 = try Cidr.parse("fd12:3456:789a::/48")
        XCTAssertTrue(v6.contains(ip("fd12:3456:789a:1::9")))
        XCTAssertFalse(v6.contains(ip("fd12:3456:7899::9")))
        XCTAssertThrowsError(try Cidr.parse("10.0.0.1"))
        XCTAssertThrowsError(try Cidr.parse("10.0.0.0/33"))
        XCTAssertThrowsError(try Cidr.parse("nope/24"))
    }

    func testExplicitNetworksMustBeLANAndNotTooBroad() throws {
        XCTAssertEqual(try parseNetworks(["192.168.1.0/24", "10.20.0.0/16"], allowLinkLocal: false).count, 2)
        XCTAssertThrowsError(try parseNetworks(["8.8.8.0/24"], allowLinkLocal: false)) { e in
            XCTAssertTrue(String(describing: e).contains("not a home-network"))
        }
        XCTAssertThrowsError(try parseNetworks(["10.0.0.0/8"], allowLinkLocal: false)) { e in
            XCTAssertTrue(String(describing: e).contains("too broad"))
        }
        XCTAssertThrowsError(try parseNetworks(["fd00::/32"], allowLinkLocal: false)) { e in
            XCTAssertTrue(String(describing: e).contains("too broad"))
        }
        XCTAssertNoThrow(try parseNetworks(["fd00::/48"], allowLinkLocal: false))
        XCTAssertThrowsError(try parseNetworks(["169.254.0.0/16"], allowLinkLocal: false))
        XCTAssertThrowsError(try parseNetworks(["169.254.0.0/16"], allowLinkLocal: true)) { e in
            XCTAssertTrue(String(describing: e).contains("metadata"))
        }
        XCTAssertThrowsError(try parseNetworks(["169.254.169.0/24"], allowLinkLocal: true)) { e in
            XCTAssertTrue(String(describing: e).contains("metadata"))
        }
        XCTAssertNoThrow(try parseNetworks(["169.254.10.0/24"], allowLinkLocal: true))
    }

    func testDefaultNetworksAreCappedAndLANOnly() throws {
        let nets = defaultNetworks(from: [
            InterfaceAddress(ip: ip("10.10.0.23"), prefix: 16),        // wide: narrowed to /24
            InterfaceAddress(ip: ip("192.168.7.9"), prefix: 24),       // already /24
            InterfaceAddress(ip: ip("fd00:1:2:3:4:5:6:7"), prefix: 56), // IPv6 ULA: narrowed to /64
            InterfaceAddress(ip: ip("8.8.4.4"), prefix: 24),           // public: skipped
            InterfaceAddress(ip: ip("127.0.0.1"), prefix: 8),          // loopback: skipped
            InterfaceAddress(ip: ip("169.254.1.1"), prefix: 16),       // link-local: skipped
            InterfaceAddress(ip: ip("100.100.1.1"), prefix: 16),       // CGNAT (Tailscale): skipped
            InterfaceAddress(ip: ip("10.10.0.99"), prefix: 24),        // same /24 as the first: deduplicated
        ])
        XCTAssertEqual(nets.map(\.description), ["10.10.0.0/24", "192.168.7.0/24", "fd00:1:2:3::/64"])
    }

    func testLANNames() {
        for s in ["nas", "nas.local", "Jellyfin.LOCAL", "pi-hole.local.", "my-nas"] {
            XCTAssertTrue(isLANName(s), "\(s) should be allowed")
        }
        for s in ["example.com", "nas.home.arpa", "localhost", "x.localhost", "", "-bad", "bad-", "a..b", "a_b.local",
                  String(repeating: "a", count: 64)] {
            XCTAssertFalse(isLANName(s), "\(s) should be refused")
        }
    }

    func testLiteralTargetsAreCheckedWithoutLookup() throws {
        let p = policy(["192.168.0.0/16", "10.0.0.0/8"])
        let calls = CallCounter()
        let t = try checkTarget(host: "192.168.1.20", port: 8096, policy: p) { name in
            calls.bump()
            return systemResolve(name)
        }
        XCTAssertEqual(t, [SocketTarget(ip: ip("192.168.1.20"), port: 8096)])
        XCTAssertEqual(calls.count, 0)
    }

    func testPublicAndLocalTargetsAreRefused() {
        let p = policy(["192.168.0.0/16", "10.0.0.0/8"])
        for host in ["8.8.8.8", "[2606:4700::1111]", "example.com", "localhost", "127.0.0.1", "169.254.169.254",
                     "::ffff:169.254.169.254", "fd00:ec2::23"] {
            XCTAssertThrowsError(try checkTarget(host: host, port: 80, policy: p), host)
        }
    }

    func testAllowListRefusesLANAddressesOutsideIt() throws {
        let p = policy(["192.168.1.0/24"])
        XCTAssertNoThrow(try checkTarget(host: "192.168.1.20", port: 80, policy: p))
        XCTAssertThrowsError(try checkTarget(host: "192.168.2.20", port: 80, policy: p)) { e in
            XCTAssertTrue(String(describing: e).contains("outside probe_networks"))
        }
        XCTAssertThrowsError(try checkTarget(host: "fe80::1", port: 22, policy: p)) { e in
            XCTAssertTrue(String(describing: e).contains("not a home-network"))
        }
        var ll = policy(["169.254.0.0/16"])
        XCTAssertThrowsError(try checkTarget(host: "169.254.10.1", port: 22, policy: ll))
        ll = Policy(networks: ll.networks, allowLinkLocal: true)
        XCTAssertNoThrow(try checkTarget(host: "169.254.10.1", port: 22, policy: ll))
        XCTAssertThrowsError(try checkTarget(host: "169.254.169.254", port: 80, policy: ll))
    }

    func testNamesResolvingPublicOrOutsideAllowListAreRefused() {
        let p = policy(["192.168.1.0/24"])
        // A .local name whose record is public: refused, with the name-specific message.
        XCTAssertThrowsError(try checkTarget(host: "nas.local", port: 80, policy: p, resolve: { _ in [addrOf("8.8.8.8")] })) { e in
            XCTAssertEqual(String(describing: e), "name resolves to a non-home-network address; refused")
        }
        // One good address and one public one: every address must pass.
        XCTAssertThrowsError(try checkTarget(host: "nas.local", port: 80, policy: p,
                                             resolve: { _ in [addrOf("192.168.1.5"), addrOf("8.8.8.8")] }))
        XCTAssertThrowsError(try checkTarget(host: "nas.local", port: 80, policy: p, resolve: { _ in [addrOf("192.168.9.5")] })) { e in
            XCTAssertEqual(String(describing: e), "name resolves outside probe_networks; refused")
        }
        XCTAssertThrowsError(try checkTarget(host: "nas.local", port: 80, policy: p, resolve: { _ in nil }))
        let ok = try? checkTarget(host: "nas.local", port: 80, policy: p, resolve: { _ in [addrOf("192.168.1.5")] })
        XCTAssertEqual(ok, [SocketTarget(ip: ip("192.168.1.5"), port: 80)])
    }

    func testResolverRejectsLocalhostWithoutAskingDNS() {
        let p = policy(["127.0.0.0/8"])
        let calls = CallCounter()
        XCTAssertThrowsError(try checkTarget(host: "localhost", port: 80, policy: p) { _ in
            calls.bump()
            return [IPAddr(text: "127.0.0.1")!]
        })
        XCTAssertEqual(calls.count, 0)
    }

    func testIPv4MappedAddressesAreUnmapped() {
        XCTAssertEqual(ip("::ffff:192.168.1.9").unmapped, ip("192.168.1.9"))
        XCTAssertEqual(ip("2001:db8::1").unmapped, ip("2001:db8::1"))
        XCTAssertEqual(ip("192.168.1.9").text, "192.168.1.9")
    }
}

/// Counts calls from a resolver closure (the closure is @Sendable, so the counter is locked).
final class CallCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var n = 0
    func bump() { lock.lock(); n += 1; lock.unlock() }
    var count: Int { lock.lock(); defer { lock.unlock() }; return n }
}

/// A literal address for use inside @Sendable closures (which can't capture the test case).
func addrOf(_ text: String) -> IPAddr { IPAddr(text: text)! }
