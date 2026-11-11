import FileProvider
import Shared
import XCTest

final class ChangeFeedTests: XCTestCase {
    private final class Journal: ChangeJournal {
        var asked: [Data] = []
        var current: Result<Data, Error> = .success(Data(repeating: 1, count: 16))
        var answer: Result<FpChanges, Error> = .success(FpChanges(updated: [], deleted: [], nextAnchor: Data(repeating: 2, count: 16)))

        func currentAnchor() throws -> Data {
            try current.get()
        }

        func changesSince(anchor: Data) throws -> FpChanges {
            asked.append(anchor)
            return try answer.get()
        }
    }

    func testX9ChangesAskTheJournalWithTheCoreAnchorAndAnswerWithAnEpochAnchor() throws {
        let journal = Journal()
        let core = Data((100..<116).map { UInt8($0) })
        let next = Data((200..<216).map { UInt8($0) })
        let changes = FpChanges(updated: [], deleted: ["42"], nextAnchor: next)
        journal.answer = .success(changes)

        let batch = try ChangeFeed.changes(in: journal, since: ItemMapping.syncAnchor(forCoreAnchor: core))

        XCTAssertEqual(journal.asked, [core])
        XCTAssertEqual(batch.changes, changes)
        XCTAssertEqual(batch.next.rawValue, next + [ItemMapping.mappingEpoch])
    }

    func testX9AnchorWithoutTheEpochExpiresAndTheJournalIsNotAsked() {
        let journal = Journal()
        let legacy = NSFileProviderSyncAnchor(Data(repeating: 9, count: 16))

        XCTAssertThrowsError(try ChangeFeed.changes(in: journal, since: legacy)) { error in
            XCTAssertEqual((error as? NSFileProviderError)?.code, .syncAnchorExpired)
        }
        XCTAssertEqual(journal.asked, [])
    }

    func testX9JournalErrorsPassThrough() {
        let journal = Journal()
        journal.answer = .failure(CoreError.AnchorExpired)

        XCTAssertThrowsError(try ChangeFeed.changes(in: journal, since: ItemMapping.syncAnchor(forCoreAnchor: Data(repeating: 3, count: 16)))) { error in
            XCTAssertEqual(error as? CoreError, .AnchorExpired)
        }
    }

    func testX9CurrentAnchorCarriesTheEpoch() {
        let journal = Journal()
        let core = Data((0..<16).map { UInt8($0) })
        journal.current = .success(core)

        XCTAssertEqual(ChangeFeed.currentAnchor(of: journal)?.rawValue, core + [ItemMapping.mappingEpoch])
    }

    func testX9NoCurrentAnchorWhenTheJournalFails() {
        let journal = Journal()
        journal.current = .failure(CoreError.Internal(detail: "store"))

        XCTAssertNil(ChangeFeed.currentAnchor(of: journal))
    }
}
