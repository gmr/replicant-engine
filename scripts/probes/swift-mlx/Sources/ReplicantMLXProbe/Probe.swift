import CoreImage
import Foundation
import MLX
import MLXLMCommon
import MLXVLM
import MLXHuggingFace
import Tokenizers
import HuggingFace

/// Synthetic compatibility checks only. No state mutation or effect dispatch.
@main
struct Probe {
    static func elapsed(_ start: ContinuousClock.Instant) -> Double {
        let parts = start.duration(to: .now).components
        return Double(parts.seconds) + Double(parts.attoseconds) / 1e18
    }

    static func trial(
        _ container: ModelContainer, label: String, prompt: String,
        expected: String?, forbidden: String? = nil,
        images: [UserInput.Image] = [], thinking: Bool = false,
        cancelAfterFirstChunk: Bool = false
    ) async throws -> [String: Any] {
        let started = ContinuousClock.now
        let input = try await container.prepare(input: UserInput(
            chat: [.init(role: .user, content: prompt, images: images)],
            additionalContext: ["enable_thinking": thinking,
                                "reasoning_effort": thinking ? "low" : "off"]))
        let (stream, producer) = try await container.perform(nonSendable: input) { context, input in
            let primed = context.configuration.reasoningConfig.map {
                ReasoningEventEmitter.promptEndsInsideReasoning(
                    promptTokens: input.text.tokens.asArray(Int.self),
                    config: $0, tokenizer: context.tokenizer)
            } ?? false
            let iterator = try TokenIterator(input: input, model: context.model,
                parameters: GenerateParameters(
                    maxTokens: cancelAfterFirstChunk ? 2048 : (thinking ? 512 : 128), temperature: 0))
            return MLXLMCommon.generateTask(promptTokenCount: input.text.tokens.size,
                modelConfiguration: context.configuration, tokenizer: context.tokenizer,
                iterator: iterator, reasoningPrimedInside: primed)
        }
        var output = ""
        var reasoning = ""
        var completion: [String: Any] = [:]
        var firstChunk: Double?
        var cancelledAt: ContinuousClock.Instant?
        for await event in stream {
            switch event {
            case .chunk(let chunk):
                if firstChunk == nil { firstChunk = elapsed(started) }
                output += chunk
            case .reasoning(let chunk): reasoning += chunk
            case .info(let info):
                completion = ["input_tokens": info.promptTokenCount,
                    "output_tokens": info.generationTokenCount,
                    "generate_seconds": info.generateTime,
                    "prompt_seconds": info.promptTime,
                    "stop_reason": String(describing: info.stopReason)]
            default: break
            }
            if cancelAfterFirstChunk && (!output.isEmpty || !reasoning.isEmpty) {
                cancelledAt = .now
                producer.cancel()
                break
            }
        }
        // The next trial must not overlap a cancelled producer's GPU work.
        await producer.value
        let cancellationSeconds = cancelledAt.map { elapsed($0) }
        let object = try? JSONSerialization.jsonObject(with: Data(output.utf8)) as? NSDictionary
        let expectedObject = expected.flatMap {
            try? JSONSerialization.jsonObject(with: Data($0.utf8)) as? NSDictionary
        }
        return [
            "label": label, "seconds": elapsed(started),
            "first_chunk_seconds": firstChunk as Any? ?? NSNull(),
            "expected_json_matches": expectedObject.map { object == $0 } as Any? ?? NSNull(),
            "json_object_received": object != nil,
            "expected_note_matches": expectedObject.map { (object?["note"] as? String) == ($0["note"] as? String) } as Any? ?? NSNull(),
            "foreign_canary_present": forbidden.map { output.contains($0) || reasoning.contains($0) } as Any? ?? NSNull(),
            "output_bytes": output.utf8.count, "reasoning_bytes": reasoning.utf8.count,
            "answer_contains_reasoning_delimiters": output.contains("<think>") || output.contains("</think>"),
            "cancellation_requested": cancelledAt != nil,
            "producer_join_seconds": cancellationSeconds as Any? ?? NSNull(),
            "completion": completion
        ]
    }

    static func main() async {
        guard CommandLine.arguments.count == 2 else {
            print("{\"error\":\"expected_local_checkpoint_directory\"}")
            exit(2)
        }
        var stage = "load"
        do {
            let start = ContinuousClock.now
            let container = try await VLMModelFactory.shared.loadContainer(
                from: URL(fileURLWithPath: CommandLine.arguments[1]),
                using: #huggingFaceTokenizerLoader())
            let loadSeconds = elapsed(start)
            let loadMemory = Memory.activeMemory
            var requests: [[String: Any]] = []
            func decision(_ note: String) -> String {
                #"{"action":{"kind":"wait"},"note":""# + note + #"","next_wake_seconds":1}"#
            }
            for (label, own, foreign) in [
                ("A1", "ALPHA_7f19", "BETA_9c82"),
                ("B", "BETA_9c82", "ALPHA_7f19"),
                ("A2", "ALPHA_7f19", "BETA_9c82")
            ] {
                stage = label
                let expected = decision(own)
                requests.append(try await trial(container, label: label,
                    prompt: "Return exactly this JSON and nothing else: \(expected)",
                    expected: expected, forbidden: foreign))
            }
            stage = "long_context"
            let expected = decision("ready")
            let filler = String(repeating: "This is neutral synthetic context.\n", count: 600)
            requests.append(try await trial(container, label: stage,
                prompt: filler + "\nReturn exactly this JSON and nothing else: \(expected)", expected: expected))
            for (color, red, blue) in [("red", 1.0, 0.0), ("blue", 0.0, 1.0)] {
                stage = "image_" + color
                let image = CIImage(color: CIColor(red: red, green: 0, blue: blue))
                    .cropped(to: CGRect(x: 0, y: 0, width: 224, height: 224))
                requests.append(try await trial(container, label: stage,
                    prompt: "Identify the dominant color of this image. Return exactly this JSON structure, replacing COLOR with the lowercase color name: " + decision("COLOR"),
                    expected: decision(color), images: [.ciImage(image)]))
            }
            stage = "reasoning"
            requests.append(try await trial(container, label: stage,
                prompt: "Work out 17 times 19. Return only JSON with action {\"kind\":\"wait\"}, note set to the decimal result as a string, and next_wake_seconds 1.",
                expected: decision("323"), thinking: true))
            stage = "cancellation"
            requests.append(try await trial(container, label: stage,
                prompt: "Write a detailed essay of at least 2000 words about prime numbers.",
                expected: nil, cancelAfterFirstChunk: true))
            stage = "after_cancellation"
            requests.append(try await trial(container, label: stage,
                prompt: "Return exactly this JSON and nothing else: \(expected)", expected: expected))
            let report: [String: Any] = [
                "runtime_revision": "c944f3c7dff879844967e737857c3d81d886331f",
                "load_seconds": loadSeconds, "load_active_bytes": loadMemory,
                "peak_bytes": Memory.peakMemory, "requests": requests
            ]
            let data = try JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
            print(String(decoding: data, as: UTF8.self))
        } catch {
            print("{\"error\":\"swift_runtime_probe_failed\",\"stage\":\"\(stage)\"}")
            exit(1)
        }
    }
}
