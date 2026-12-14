// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "ReplicantMLXProbe",
    platforms: [.macOS(.v14)],
    dependencies: [
        .package(url: "https://github.com/aleroot/mlx-swift-lm", revision: "c944f3c7dff879844967e737857c3d81d886331f"),
        .package(url: "https://github.com/ml-explore/mlx-swift", exact: "0.33.0"),
        .package(url: "https://github.com/huggingface/swift-transformers", exact: "1.3.3"),
        .package(url: "https://github.com/huggingface/swift-huggingface", exact: "0.9.0")
    ],
    targets: [
        .executableTarget(name: "ReplicantEmbeddingWorker", dependencies: [
            .product(name: "MLX", package: "mlx-swift"),
            .product(name: "MLXLMCommon", package: "mlx-swift-lm"),
            .product(name: "MLXEmbedders", package: "mlx-swift-lm"),
            .product(name: "MLXHuggingFace", package: "mlx-swift-lm"),
            .product(name: "Tokenizers", package: "swift-transformers"),
            .product(name: "HuggingFace", package: "swift-huggingface")
        ]),
        .executableTarget(name: "ReplicantMLXProbe", dependencies: [
            .product(name: "MLX", package: "mlx-swift"),
            .product(name: "MLXLMCommon", package: "mlx-swift-lm"),
            .product(name: "MLXVLM", package: "mlx-swift-lm"),
            .product(name: "MLXHuggingFace", package: "mlx-swift-lm"),
            .product(name: "Tokenizers", package: "swift-transformers"),
            .product(name: "HuggingFace", package: "swift-huggingface")
        ]),
        .executableTarget(name: "ReplicantMLXWorker", dependencies: [
            .product(name: "MLX", package: "mlx-swift"),
            .product(name: "MLXLMCommon", package: "mlx-swift-lm"),
            .product(name: "MLXVLM", package: "mlx-swift-lm"),
            .product(name: "MLXHuggingFace", package: "mlx-swift-lm"),
            .product(name: "Tokenizers", package: "swift-transformers"),
            .product(name: "HuggingFace", package: "swift-huggingface")
        ])
    ]
)
