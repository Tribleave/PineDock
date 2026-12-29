// SPDX-License-Identifier: MIT
// Used only by scripts/check-lazy.py, in its disposable XDG and D-Bus session.
#include <QCoreApplication>
#include <QUrl>
#include <KIO/CopyJob>
#include <KIO/RestoreJob>
#include <QDebug>

int main(int argc, char **argv) {
    QCoreApplication app(argc, argv);
    if (argc != 2) return 1;
    const auto source = QUrl::fromLocalFile(QString::fromUtf8(argv[1]));
    auto *job = KIO::trash(source, KIO::HideProgressInfo);
    QUrl recycled;
    QObject::connect(job, &KIO::CopyJob::copyingDone,
        [&](KIO::Job *, const QUrl &, const QUrl &dest, const QDateTime &, bool, bool) {
            recycled = dest;
        });
    if (!job->exec() || recycled.scheme() != "trash") {
        qWarning() << job->errorString();
        return 2;
    }
    auto *restore = KIO::restoreFromTrash({recycled}, KIO::HideProgressInfo);
    if (!restore->exec()) {
        qWarning() << restore->errorString();
        return 3;
    }
    return 0;
}
