// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "ObuntuCompanion",
    platforms: [
        .iOS(.v16),
        .macOS(.v13),
    ],
    products: [
        .library(
            name: "ObuntuCompanionCore",
            targets: ["ObuntuCompanionCore"]
        ),
    ],
    targets: [
        .target(
            name: "ObuntuCompanionCore",
            path: "Sources/ObuntuCompanion",
            exclude: [
                "App",
                "Views",
            ]
        ),
        .testTarget(
            name: "ObuntuCompanionTests",
            dependencies: ["ObuntuCompanionCore"],
            path: "Tests/ObuntuCompanionTests"
        ),
    ]
)
