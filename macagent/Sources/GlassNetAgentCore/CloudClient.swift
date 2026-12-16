import Foundation

/// A failed cloud call. `transient` means retry with backoff; `rejected` means the cloud answered and refused.
public enum CloudError: Error, Equatable, Sendable, CustomStringConvertible {
    case transient(String)
    case rejected(status: Int, message: String)

    public var description: String {
        switch self {
        case .transient(let message): return message
        case .rejected(_, let message): return message
        }
    }
}

public struct PairRequest: Codable, Equatable, Sendable {
    public let code: String
    public let name: String
    public let os: String
    public let version: String
}

public struct PairReply: Codable, Equatable, Sendable {
    public let agentId: String
    public let name: String
    public let token: String
    public let intervalSecs: Int?

    enum CodingKeys: String, CodingKey {
        case agentId = "agent_id"
        case name, token
        case intervalSecs = "interval_secs"
    }
}

public struct CheckinBody: Codable, Equatable, Sendable {
    public let version: String
    public let uptime: Int
    public let services: [ProbeResult]
}

public struct CheckinReply: Codable, Equatable, Sendable {
    public let intervalSecs: Int?
    public let services: [ServiceConfig]

    enum CodingKeys: String, CodingKey {
        case intervalSecs = "interval_secs"
        case services
    }

    public init(intervalSecs: Int?, services: [ServiceConfig]) {
        self.intervalSecs = intervalSecs
        self.services = services
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        intervalSecs = try c.decodeIfPresent(Int.self, forKey: .intervalSecs)
        services = try c.decodeIfPresent([ServiceConfig].self, forKey: .services) ?? []
    }
}

/// Refuses every redirect: the response is returned as it is, and the agent treats it as a refusal.
final class NoRedirectDelegate: NSObject, URLSessionTaskDelegate, @unchecked Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

/// HTTPS client for the agent endpoints. TLS is verified by the system; redirects are never followed.
public final class CloudClient: Sendable {
    private let base: String
    private let session: URLSession
    private static let maxReplyBytes = 256 * 1024

    public init(server: String) throws {
        base = try validateServer(server)
        let config = URLSessionConfiguration.ephemeral
        config.timeoutIntervalForRequest = 30
        config.timeoutIntervalForResource = 60
        config.httpShouldSetCookies = false
        config.httpCookieAcceptPolicy = .never
        session = URLSession(configuration: config, delegate: NoRedirectDelegate(), delegateQueue: nil)
    }

    public func pair(code: String, name: String, os: String, version: String) async throws -> PairReply {
        let data = try await post("/v1/agents/pair", bearer: nil,
                                  body: PairRequest(code: code, name: name, os: os, version: version))
        return try decode(PairReply.self, data)
    }

    public func checkin(token: String, body: CheckinBody) async throws -> CheckinReply {
        let data = try await post("/v1/agents/checkin", bearer: token, body: body)
        return try decode(CheckinReply.self, data)
    }

    private func post<Body: Encodable & Sendable>(_ path: String, bearer: String?, body: Body) async throws -> Data {
        guard let url = URL(string: base + path) else { throw CloudError.transient("invalid server URL") }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        if let bearer {
            request.setValue("Bearer \(bearer)", forHTTPHeaderField: "Authorization")
        }
        request.httpBody = try JSONEncoder().encode(body)
        let data: Data
        let response: URLResponse
        do {
            (data, response) = try await session.data(for: request)
        } catch let error as URLError {
            throw CloudError.transient(friendly(error))
        }
        guard let http = response as? HTTPURLResponse else {
            throw CloudError.transient("no reply from the cloud")
        }
        let status = http.statusCode
        if status == 429 || status >= 500 {
            throw CloudError.transient("cloud answered HTTP \(status)")
        }
        guard (200..<300).contains(status) else {
            throw CloudError.rejected(status: status, message: detail(of: data, status: status))
        }
        guard data.count <= Self.maxReplyBytes else {
            throw CloudError.rejected(status: status, message: "unexpected reply from the cloud")
        }
        return data
    }

    private func decode<T: Decodable>(_ type: T.Type, _ data: Data) throws -> T {
        do {
            return try JSONDecoder().decode(type, from: data)
        } catch {
            throw CloudError.rejected(status: 200, message: "unexpected reply from the cloud")
        }
    }
}

/// FastAPI errors look like {"detail": "..."}. Anything else gets the status code.
func detail(of data: Data, status: Int) -> String {
    if let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
       let text = object["detail"] as? String {
        return text
    }
    return "HTTP \(status)"
}

func friendly(_ error: URLError) -> String {
    switch error.code {
    case .timedOut: return "timed out"
    case .cannotConnectToHost, .cannotFindHost, .networkConnectionLost, .notConnectedToInternet, .dnsLookupFailed:
        return "could not connect"
    case .secureConnectionFailed, .serverCertificateUntrusted, .serverCertificateHasBadDate,
         .serverCertificateNotYetValid, .serverCertificateHasUnknownRoot, .clientCertificateRejected:
        return "TLS certificate or handshake failed"
    default:
        return "request failed"
    }
}
