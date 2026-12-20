import Foundation

/// What a file or a folder takes on the disk.
public enum FolderSize {
    private static let keys: Set<URLResourceKey> = [.totalFileAllocatedSizeKey, .isDirectoryKey]

    public static func of(_ file: URL) -> Int64 {
        let values = try? file.resourceValues(forKeys: keys)
        guard values?.isDirectory == true else { return Int64(values?.totalFileAllocatedSize ?? 0) }
        let inside = FileManager.default.enumerator(at: file, includingPropertiesForKeys: Array(keys))
        var bytes: Int64 = 0
        while let next = inside?.nextObject() as? URL {
            bytes += Int64((try? next.resourceValues(forKeys: keys))?.totalFileAllocatedSize ?? 0)
        }
        return bytes
    }
}
