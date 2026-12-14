// swift-tools-version: 6.2
import PackageDescription

// The Rust core is linked in as a static library. Build it first with scripts/build-rust.sh
// (build-app.sh does that for you); it lands in build/rust.
let rustLibraryDirectory = Context.packageDirectory + "/build/rust"

let package = Package(
    name: "WiiDiscDrawer",
    defaultLocalization: "en",
    platforms: [.macOS(.v26)],
    products: [
        .executable(name: "WiiDiscDrawer", targets: ["WiiDiscDrawer"]),
        .library(name: "DrawerKit", targets: ["DrawerKit"]),
    ],
    targets: [
        // The C interface of crates/drawer-ffi.
        .systemLibrary(name: "CDrawer", path: "Sources/CDrawer"),
        // Swift access to the core: typed calls, progress and cancelling. No UI.
        .target(
            name: "DrawerKit",
            dependencies: ["CDrawer"],
            linkerSettings: [.unsafeFlags(["-L", rustLibraryDirectory])]
        ),
        .executableTarget(
            name: "WiiDiscDrawer",
            dependencies: ["DrawerKit"],
            resources: [.process("Resources")],
            swiftSettings: [.defaultIsolation(MainActor.self)]
        ),
        .testTarget(name: "DrawerKitTests", dependencies: ["DrawerKit"]),
    ]
)
