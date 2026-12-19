import Testing
@testable import PacerCore

/// The old `group.` prefix made macOS ask about other apps' data at every launch
/// (docs/research/tcc-app-management.md). A test runner has no entitlement to read, so it gets
/// what the published build is signed with.
@Test func theAppGroupIsNamedByTheTeam() {
    #expect(AppGroup.identifier == "YZXWMJ5VBY.com.ericandrechek.pacer")
}
