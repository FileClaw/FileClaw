#pragma once

#include <QtCore/QByteArray>
#include <QtCore/QList>
#include <QtQuickTest/quicktest.h>
#include <cstdint>
#include <vector>

namespace fileclaw_qml_tests {

// Runs the QML tests like qmltestrunner, with the same options. Without
// -input, the tests come from source_dir.
inline ::std::int32_t
run_quick_tests(const QList<QByteArray>& args, const QByteArray& source_dir)
{
    std::vector<QByteArray> storage(args.begin(), args.end());
    std::vector<char*> argv;
    for (auto& arg : storage)
        argv.push_back(arg.data());
    argv.push_back(nullptr);
    return quick_test_main(int(storage.size()), argv.data(), "fileclaw", source_dir.constData());
}

}
