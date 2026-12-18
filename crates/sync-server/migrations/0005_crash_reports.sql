-- Crash reports a user chose to send from the app ("Send" in Settings >
-- About > Crash reports). Read back by their short code; kept 30 days.
CREATE TABLE crash_reports (
    code TEXT PRIMARY KEY,
    created_at BIGINT NOT NULL,
    body TEXT NOT NULL
);
CREATE INDEX crash_reports_created ON crash_reports(created_at);
