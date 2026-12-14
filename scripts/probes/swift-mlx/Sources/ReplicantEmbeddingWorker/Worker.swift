import Foundation
import Darwin
import MLX
import MLXEmbedders
import MLXLMCommon
import MLXHuggingFace
import Tokenizers
import HuggingFace

struct Request: Decodable, Sendable {
    let `protocol`: Int
    let request_id: String
    let life_id: String
    let generation: String
    let encoder_id: String
    let revision: String
    let mode: String
    let mode_version: String
    let texts: [String]
}
@main
struct Worker {
    static let prefix = "Instruct: Retrieve relevant passages about the query.\nQuery:"
    static func main() async {
        guard CommandLine.arguments.count == 4 else { exit(2) }
        let encoder = CommandLine.arguments[2]
        let revision = CommandLine.arguments[3]
        do {
            let container = try await EmbedderModelFactory.shared.loadContainer(
                from: URL(fileURLWithPath: CommandLine.arguments[1]), using: #huggingFaceTokenizerLoader())
            var pending = Data()
            var buffer = [UInt8](repeating: 0, count: 4096)
            while true {
                let count = Darwin.read(STDIN_FILENO, &buffer, buffer.count)
                if count < 0 { if errno == EINTR { continue }; exit(1) }
                if count == 0 { if !pending.isEmpty { exit(2) }; return }
                pending.append(contentsOf: buffer[..<count])
                while let end = pending.firstIndex(of: 10) {
                    let line = pending[..<end]
                    guard line.count < 65536 else { exit(2) }
                    let r = try JSONDecoder().decode(Request.self, from: line)
                    pending.removeSubrange(...end)
                    guard r.protocol == 1, r.mode_version == "qwen3-last-token-v1", r.encoder_id == encoder, r.revision == revision,
                        !r.life_id.isEmpty, !r.generation.isEmpty, !r.request_id.isEmpty,
                        ["query", "document"].contains(r.mode), (1...16).contains(r.texts.count),
                        r.texts.allSatisfy({ !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && $0.utf8.count <= 2048 }) else { exit(2) }
                    // Individual, unpadded sequences avoid padding-sensitive pooling.
                    // No KV cache or chat state is retained between texts or lives.
                    let result = try await container.perform { context -> ([[Float]], [Int]) in
                        var vectors: [[Float]] = []
                        var counts: [Int] = []
                        for text in r.texts {
                            let input = r.mode == "query" ? prefix + text : text
                            let tokens = context.tokenizer.encode(text: input, addSpecialTokens: true)
                            guard (1...1024).contains(tokens.count) else { throw CocoaError(.coderInvalidValue) }
                            let output = context.model(MLXArray(tokens)[.newAxis], positionIds: nil, tokenTypeIds: nil, attentionMask: nil)
                            let pooled = Pooling(strategy: .last)(output, normalize: false, applyLayerNorm: false).asType(.float32)
                            let vector = pooled / MLX.maximum(MLX.sqrt(MLX.sum(pooled * pooled, axis: -1, keepDims: true)), MLXArray(Float(1e-12)))
                            try MLX.checkedEval(vector)
                            let values = vector.asArray(Float.self)
                            guard values.count == 1024, values.allSatisfy({ $0.isFinite }) else { throw CocoaError(.coderInvalidValue) }
                            vectors.append(values)
                            counts.append(tokens.count)
                        }
                        return (vectors, counts)
                    }
                    let reply: [String: Any] = ["protocol":1, "request_id":r.request_id,
                        "life_id":r.life_id, "generation":r.generation, "encoder_id":encoder,
                        "revision":revision, "mode":r.mode, "mode_version":r.mode_version, "dimension":1024,
                        "vectors":result.0, "token_counts":result.1]
                    var data = try JSONSerialization.data(withJSONObject: reply, options: [.sortedKeys])
                    data.append(10)
                    FileHandle.standardOutput.write(data)
                }
                guard pending.count < 65536 else { exit(2) }
            }
        } catch { exit(1) }
    }
}
