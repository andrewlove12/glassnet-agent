import Darwin

/// This machine's IPv4 and IPv6 addresses (up interfaces only), with prefix lengths taken from the netmasks.
public func localInterfaceAddresses() -> [InterfaceAddress] {
    var head: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&head) == 0, let first = head else { return [] }
    defer { freeifaddrs(head) }
    var out: [InterfaceAddress] = []
    var cursor: UnsafeMutablePointer<ifaddrs>? = first
    while let node = cursor {
        let entry = node.pointee
        cursor = entry.ifa_next
        guard let addr = entry.ifa_addr, let mask = entry.ifa_netmask,
              (entry.ifa_flags & UInt32(IFF_UP)) != 0 else { continue }
        switch Int32(addr.pointee.sa_family) {
        case AF_INET:
            let sin = addr.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee }
            let msk = mask.withMemoryRebound(to: sockaddr_in.self, capacity: 1) { $0.pointee }
            let ip = IPAddr(raw: withUnsafeBytes(of: sin.sin_addr) { Array($0) })
            let bits = withUnsafeBytes(of: msk.sin_addr) { Array($0) }.reduce(0) { $0 + $1.nonzeroBitCount }
            out.append(InterfaceAddress(ip: ip, prefix: bits))
        case AF_INET6:
            let sin6 = addr.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { $0.pointee }
            let msk = mask.withMemoryRebound(to: sockaddr_in6.self, capacity: 1) { $0.pointee }
            let ip = IPAddr(raw: withUnsafeBytes(of: sin6.sin6_addr) { Array($0) })
            let bits = withUnsafeBytes(of: msk.sin6_addr) { Array($0) }.reduce(0) { $0 + $1.nonzeroBitCount }
            out.append(InterfaceAddress(ip: ip, prefix: bits))
        default:
            continue
        }
    }
    return out
}
