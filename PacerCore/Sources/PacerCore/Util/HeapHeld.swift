import Darwin

/// What the heap has in use, and what it holds on to: for a measurement to tell the two apart.
///
/// A footprint counts both. After the tabs were walked the menu bar's label alone read 60 MB
/// where it reads 18 MB by itself, and that looks as if the tabs that were left kept something.
/// They do not: 25 MB was in use (8 MB before), 8 MB of it the Swift runtime's own record of every
/// kind of view that was ever shown, the rest tables that AppKit and Core Foundation fill once,
/// and under 1 MB what Pacer keeps to show a tab at once when it is opened again (`LastAnswers`).
/// The other half was memory that was freed and that the allocator has not handed back. It hands
/// back nothing when asked, either (`malloc_zone_pressure_relief` said 0 bytes at the end of
/// every page, with the allocator as the app has it, `MallocSpaceEfficient`), so there is nothing
/// here that frees on leaving a tab: what can go down is how much a tab needs at its highest.
public enum HeapHeld {
    public struct Sizes: Sendable {
        /// In blocks that somebody has.
        public var inUse: Int
        /// In use, and freed but still the heap's.
        public var held: Int
    }

    public static func now() -> Sizes {
        var stats = malloc_statistics_t()
        malloc_zone_statistics(nil, &stats)
        return Sizes(inUse: stats.size_in_use, held: stats.size_allocated)
    }
}
