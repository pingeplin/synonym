import Foundation

/// A time of day as text, 12-hour, with the month and day when it is not today
/// (spec 2611.0007, "Clock text uses 12-hour time"). It does not depend on the system language.
enum ClockText {
    /// `milliseconds` and `now` are Unix milliseconds.
    static func text(milliseconds: Int64, now: Int64, timeZone: TimeZone) -> String {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = timeZone
        let date = Date(timeIntervalSince1970: Double(milliseconds) / 1000)
        let today = Date(timeIntervalSince1970: Double(now) / 1000)
        let parts = calendar.dateComponents([.month, .day, .hour, .minute], from: date)
        let hour = parts.hour ?? 0
        let minute = parts.minute ?? 0
        let half = hour < 12 ? "上午" : "下午"
        let hourOfHalf = hour % 12 == 0 ? 12 : hour % 12
        let time = "\(half) \(hourOfHalf):\(minute < 10 ? "0" : "")\(minute)"
        if calendar.isDate(date, inSameDayAs: today) {
            return time
        }
        return "\(parts.month ?? 0)/\(parts.day ?? 0) \(time)"
    }
}
