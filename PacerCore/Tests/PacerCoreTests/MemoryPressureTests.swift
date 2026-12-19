import Foundation
import Testing
@testable import PacerCore

@Suite("Memory pressure level")
struct MemoryPressureTests {
    @Test func itIsNormalUntilTheSystemSaysOtherwise() {
        let pressure = MemoryPressure()
        #expect(pressure.level == .normal)
        pressure.set(.critical)
        #expect(pressure.level == .critical)
    }

    @Test func levelsOrderBySeverity() {
        #expect(MemoryPressure.Level.normal < .warning)
        #expect(MemoryPressure.Level.warning < .critical)
    }

    /// Whatever this machine's state, the sysctl must be readable and map to a
    /// level; a renamed key would silently report normal for ever.
    @Test func theKernelKeyExists() {
        var value: Int32 = 0
        var size = MemoryLayout<Int32>.size
        #expect(sysctlbyname("kern.memorystatus_vm_pressure_level", &value, &size, nil, 0) == 0)
        #expect([1, 2, 4].contains(value))
    }
}
