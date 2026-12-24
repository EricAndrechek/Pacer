import Foundation
import PacerCore

/// The part of the check-in that the app knows by itself.
extension CheckIn {
    /// What somebody chose for what the app draws, and how far setting up has come. No free text: a
    /// chip for one model has the model's name in it, and one for an account its id, so those are only
    /// counted.
    /// `menuBar` is the engine's `menubar` as the label draws it.
    public static func choices(_ store: UserDefaults, menuBar: MenuBarLabelSettings.Values) -> Telemetry.Attributes {
        let chips = menuBar.chips.split(separator: ",")
        let usual = chips.filter { AnalyticsSettings.builtInChips.contains(String($0)) }
        func word(_ raw: String?, of words: Set<String>) -> Telemetry.Value {
            .string(AnalyticsSettings.sendable(raw, policy: .fixed(words)) ?? "default")
        }
        return [
            "settings.menu_bar_chips": .string(usual.joined(separator: ",")),
            "settings.menu_bar_scoped_chips": .int(chips.count - usual.count),
            "settings.menu_bar_icon_style": word(menuBar.iconStyle, of: AnalyticsSettings.iconStyles),
            "settings.time_range": word(store.string(forKey: PacerPreferenceKeys.timeRange), of: AnalyticsSettings.timeRanges),
            "setup.state": .string(SetupState.now(in: store).rawValue),
        ]
    }

    /// Whether the engine counts while the app is closed. `needs_approval` is somebody who wants it
    /// to, and has it off in macOS's Login Items.
    public static func background(_ registration: BackgroundAgent.Registration) -> Telemetry.Attributes {
        let word = switch registration {
        case .on: "on"
        case .off: "off"
        case .needsApproval: "needs_approval"
        }
        return ["setup.background": .string(word)]
    }

    /// Since when this Mac has Pacer. Kept by every version since 0.8.2.
    public static func install(_ store: UserDefaults, now: Date) -> Telemetry.Attributes {
        let first = CheckInFields.installFirstSeen(
            stored: store.string(forKey: PacerPreferenceKeys.installFirstSeen), earliestEvidence: nil, now: now)
        if first.save { store.set(first.day, forKey: PacerPreferenceKeys.installFirstSeen) }
        return [
            "install.first_seen": .string(first.day),
            "install.age_days": .int(CheckInFields.installAgeDays(firstSeen: first.day, now: now)),
        ]
    }

    /// What the app did since the last check-in, and how its updates go. Counted from zero again
    /// after this. `sparkleChecked` is when Sparkle last asked.
    public static func life(_ store: UserDefaults, launches: Int, uncleanExits: Int, launchedAt: Date,
                            isLoginItem: Bool, sparkleChecked: Date?, now: Date) -> Telemetry.Attributes {
        let origins = LaunchOrigin.drain(store: store)
        var fields: Telemetry.Attributes = [
            "lifecycle.restarts": .int(launches),
            "lifecycle.unclean_exits": .int(uncleanExits),
            "lifecycle.launches_login": .int(origins.login),
            "lifecycle.launches_manual": .int(origins.manual),
            "lifecycle.uptime_hours": .double((now.timeIntervalSince(launchedAt) / 360).rounded() / 10),
            "lifecycle.login_item": .bool(isLoginItem),
        ]
        if let sparkleChecked {
            fields["lifecycle.sparkle_last_check_hours"] = .int(Int(now.timeIntervalSince(sparkleChecked) / 3_600))
        }
        if let update = UpdateOutcomeLog.last(store: store) {
            fields["lifecycle.update_result"] = .string(update.result)
            fields["lifecycle.update_version"] = update.version.map(Telemetry.Value.string)
            // "found" a week ago is an update that does not get in.
            fields["lifecycle.update_result_hours"] = UpdateOutcomeLog.resultAgeHours(now: now, store: store)
                .map(Telemetry.Value.int)
            fields["lifecycle.update_error"] = update.error.map(Telemetry.Value.string)
            fields["lifecycle.update_delta"] = update.delta.map(Telemetry.Value.bool)
        }
        return fields
    }

    /// The Mac. `logs` is Pacer's folder of them.
    public static func mac(home: URL = .homeDirectory, logs: URL,
                           environment: [String: String] = ProcessInfo.processInfo.environment) -> Telemetry.Attributes {
        let (process, files) = (ProcessInfo.processInfo, FileManager.default)
        let system = process.operatingSystemVersion
        var fields: Telemetry.Attributes = [
            "env.macos": .string("\(system.majorVersion).\(system.minorVersion)"),
            "env.model": .string(MacModelName.identifier),
            "env.model_name": .string(MacModelName.name(for: MacModelName.identifier)),
            "env.ram_gb": .int(Int(process.physicalMemory / 1_073_741_824)),
            "env.timezone_utc_offset_hours": .double(Double(TimeZone.current.secondsFromGMT()) / 3_600),
            "env.has_dot_claude": .bool(files.fileExists(atPath: home.appending(path: ".claude").path)),
            "env.has_config_claude": .bool(files.fileExists(atPath: home.appending(path: ".config/claude").path)),
            "env.claude_config_dir_set": .bool(environment["CLAUDE_CONFIG_DIR"]?.isEmpty == false),
            "storage.logs_size_band": .string(StorageBands.logs(bytes: FolderSize.of(logs))),
        ]
        for (key, word) in LocaleFields.current() { fields[key] = .string(word) }
        let free = try? home.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey])
            .volumeAvailableCapacityForImportantUsage
        if let free { fields["env.free_disk_gb_bucket"] = .int(TelemetryBands.gigabytesBucket(bytes: free)) }
        return fields
    }

    /// Which widgets are placed.
    public static func widgets(_ placed: [WidgetInventory.Item]) -> Telemetry.Attributes {
        let names = placed.map { "\($0.kind):\($0.family)" }.sorted()
        return ["widgets.installed": .string(names.joined(separator: ",")), "widgets.count": .int(names.count)]
    }
}
