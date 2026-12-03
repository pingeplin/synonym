/// The issue list and the menu-bar mark, as the views read them (spec 2611.0007,
/// "Menu bar icon shows issues while running", "Issue list actions signal or reveal").
extension HostController {
    var markVariant: MarkVariant {
        MarkVariant(state: state, hasIssues: !activityDigest.issues.isEmpty)
    }

    var issueList: IssueListModel {
        IssueListModel(issues: activityDigest.issues)
    }

    func perform(_ row: IssueRow) async {
        switch row.action {
        case .retry(let errorClass): await retryIssues(errorClass)
        case .reveal: await revealIssue(row.issue)
        }
    }

    func retryAll(_ list: IssueListModel) async {
        for errorClass in list.retryClasses {
            await retryIssues(errorClass)
        }
    }
}
