import XCTest

final class StorageUsageTests: XCTestCase {
    private static let quotaNote = "這是 NAS 的管理員給這個帳號的配額。"
    private static let unlimitedNote = "NAS 的管理員沒有限制這個帳號的空間。"

    func testH60SizeTextUsesBinaryStepsAndAtMostOneDecimal() {
        let expected: [(UInt64, String)] = [
            (0, "0 MB"),
            (512, "512 MB"),
            (1023, "1023 MB"),
            (1024, "1 GB"),
            (1075, "1 GB"),
            (1076, "1.1 GB"),
            (1536, "1.5 GB"),
            (1_048_524, "1023.9 GB"),
            (1_048_525, "1 TB"),
            (1_048_576, "1 TB"),
            (1_258_291, "1.2 TB"),
            (4_194_304, "4 TB"),
            (2_147_483_648, "2048 TB"),
        ]
        for (megabytes, text) in expected {
            XCTAssertEqual(StorageSize.text(megabytes: megabytes), text, "\(megabytes) MB")
        }
    }

    func testH61QuotaShowsABarAndBothSizes() {
        let quarter = StorageUsage(quotaMb: 4096, usedMb: 1024)
        let board = StorageUsage(quotaMb: 4_194_304, usedMb: 1_258_291)

        XCTAssertEqual(quarter.fraction, 0.25)
        XCTAssertEqual(quarter.text, "已使用 1 GB，共 4 GB")
        XCTAssertEqual(quarter.note, Self.quotaNote)
        XCTAssertEqual(board.text, "已使用 1.2 TB，共 4 TB")
    }

    func testH61FractionStaysBetween0And1() {
        let over = StorageUsage(quotaMb: 1024, usedMb: 2048)
        let unused = StorageUsage(quotaMb: 1024, usedMb: 0)

        XCTAssertEqual(over.fraction, 1)
        XCTAssertEqual(over.text, "已使用 2 GB，共 1 GB")
        XCTAssertEqual(unused.fraction, 0)
        XCTAssertEqual(unused.text, "已使用 0 MB，共 1 GB")
        XCTAssertEqual(unused.note, Self.quotaNote)
    }

    func testH61NoQuotaShowsTheUsageWithoutABar() {
        let usage = StorageUsage(quotaMb: 0, usedMb: 1_258_291)

        XCTAssertNil(usage.fraction)
        XCTAssertEqual(usage.text, "已使用 1.2 TB")
        XCTAssertEqual(usage.note, Self.unlimitedNote)
    }

    func testH61NoQuotaAndNoUsageIsNotShownAsAMeasuredUsage() {
        let usage = StorageUsage(quotaMb: 0, usedMb: 0)

        XCTAssertNil(usage.fraction)
        XCTAssertEqual(usage.text, "沒有設定配額")
        XCTAssertEqual(usage.note, Self.unlimitedNote)
    }
}
