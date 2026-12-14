cmake_minimum_required(VERSION 3.24)
project(FileClaw VERSION 0.1.0 LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

find_package(ECM 6.0 REQUIRED NO_MODULE)
list(APPEND CMAKE_MODULE_PATH "${ECM_MODULE_PATH}")
include(KDEInstallDirs6)
find_package(Qt6 6.9 REQUIRED COMPONENTS Core DBus Gui Qml Quick QuickControls2 QuickTest Widgets Test)
find_package(KF6Kirigami 6.0 REQUIRED)
find_package(KF6 6.0 REQUIRED COMPONENTS KIO Service)
qt_standard_project_setup(REQUIRES 6.9)

include(FetchContent)
FetchContent_Declare(CxxQt
    GIT_REPOSITORY https://github.com/KDAB/cxx-qt-cmake.git
    GIT_TAG 64e63f560737b3b7f85ef8267c5918e4b8176d5a # 0.10.0
)
FetchContent_MakeAvailable(CxxQt)

cxx_qt_import_crate(
    MANIFEST_PATH Cargo.toml
    CRATES fileclaw_bridge
    LOCKED
    QT_MODULES Qt6::Core Qt6::Qml
)
cxx_qt_import_qml_module(fileclaw_qml_bridge
    URI FileClaw.Bridge
    SOURCE_CRATE fileclaw_bridge
)

qt_add_executable(fileclaw cpp/main.cpp cpp/secretstore.cpp cpp/secretstore.h cpp/desktopsession.cpp cpp/desktopsession.h cpp/language.cpp cpp/language.h cpp/fileeditor.cpp cpp/fileeditor.h)
set_source_files_properties(qml/PrivateKeySelector.qml PROPERTIES QT_RESOURCE_ALIAS PrivateKeySelector.qml)
set_source_files_properties(qml/BookmarkManager.qml PROPERTIES QT_RESOURCE_ALIAS BookmarkManager.qml)
set_source_files_properties(qml/ColumnMenu.qml PROPERTIES QT_RESOURCE_ALIAS ColumnMenu.qml)
set_source_files_properties(qml/FolderPane.qml PROPERTIES QT_RESOURCE_ALIAS FolderPane.qml)
set_source_files_properties(qml/FolderHistory.qml PROPERTIES QT_RESOURCE_ALIAS FolderHistory.qml)
set_source_files_properties(qml/SortHeader.qml PROPERTIES QT_RESOURCE_ALIAS SortHeader.qml)
set_source_files_properties(qml/ZoomShortcuts.qml PROPERTIES QT_RESOURCE_ALIAS ZoomShortcuts.qml)
set_source_files_properties(qml/StatusDot.qml PROPERTIES QT_RESOURCE_ALIAS StatusDot.qml)
set_source_files_properties(qml/ListZoom.qml PROPERTIES QT_RESOURCE_ALIAS ListZoom.qml)
set_source_files_properties(qml/ColumnHeader.qml PROPERTIES QT_RESOURCE_ALIAS ColumnHeader.qml)
set_source_files_properties(qml/PaneMenu.qml PROPERTIES QT_RESOURCE_ALIAS PaneMenu.qml)
set_source_files_properties(qml/Main.qml PROPERTIES QT_RESOURCE_ALIAS Main.qml)
set_source_files_properties(qml/FileList.qml PROPERTIES QT_RESOURCE_ALIAS FileList.qml)
set_source_files_properties(qml/TransferQueue.qml PROPERTIES QT_RESOURCE_ALIAS TransferQueue.qml)
set_source_files_properties(qml/SiteManager.qml PROPERTIES QT_RESOURCE_ALIAS SiteManager.qml)
set_source_files_properties(qml/DesktopPreferences.qml PROPERTIES QT_RESOURCE_ALIAS DesktopPreferences.qml)
set_source_files_properties(qml/DialogTree.qml PROPERTIES QT_RESOURCE_ALIAS DialogTree.qml)
set_source_files_properties(qml/DialogGroup.qml PROPERTIES QT_RESOURCE_ALIAS DialogGroup.qml)
set_source_files_properties(qml/EditorDialog.qml PROPERTIES QT_RESOURCE_ALIAS EditorDialog.qml)
set_source_files_properties(qml/MessageLog.qml PROPERTIES QT_RESOURCE_ALIAS MessageLog.qml)
set_source_files_properties(qml/ClearPrivateData.qml PROPERTIES QT_RESOURCE_ALIAS ClearPrivateData.qml)
set_source_files_properties(qml/SizeFormat.js PROPERTIES QT_RESOURCE_ALIAS SizeFormat.js)
set_source_files_properties(qml/DateFormat.js PROPERTIES QT_RESOURCE_ALIAS DateFormat.js)
qt_add_qml_module(fileclaw
    URI FileClaw.App
    VERSION 1.0
    # Native installs resolve the system Qt and Kirigami QML plugins at runtime.
    NO_IMPORT_SCAN
    QML_FILES qml/FolderPane.qml qml/BookmarkManager.qml qml/PrivateKeySelector.qml qml/PaneMenu.qml qml/ZoomShortcuts.qml qml/ListZoom.qml qml/StatusDot.qml qml/ColumnHeader.qml qml/SortHeader.qml qml/FolderHistory.qml qml/ColumnMenu.qml qml/EditorDialog.qml qml/ClearPrivateData.qml qml/MessageLog.qml qml/SizeFormat.js qml/DateFormat.js qml/DialogTree.qml qml/DialogGroup.qml qml/Main.qml qml/DesktopPreferences.qml qml/FileList.qml qml/TransferQueue.qml qml/SiteManager.qml
)
target_compile_definitions(fileclaw PRIVATE FILECLAW_VERSION="${PROJECT_VERSION}")
target_link_libraries(fileclaw PRIVATE Qt6::Quick Qt6::QuickControls2 Qt6::Widgets Qt6::DBus KF6::KIOGui KF6::Service fileclaw_qml_bridge)
qt_add_resources(fileclaw "icons" PREFIX "/" BASE data FILES data/icons/fileclaw.svg)
install(TARGETS fileclaw RUNTIME DESTINATION "${KDE_INSTALL_BINDIR}")
install(FILES data/icons/fileclaw.svg DESTINATION "${KDE_INSTALL_ICONDIR}/hicolor/scalable/apps")

# Opt-in check against the desktop's real secret service: cmake --build build --target secretstore_test
add_executable(secretstore_test EXCLUDE_FROM_ALL tests/secretstore_test.cpp cpp/secretstore.cpp cpp/secretstore.h)
target_link_libraries(secretstore_test PRIVATE Qt6::Gui Qt6::DBus)
# Opt-in check against the desktop's real power management: cmake --build build --target sleepinhibitor_test
add_executable(sleepinhibitor_test EXCLUDE_FROM_ALL tests/sleepinhibitor_test.cpp cpp/desktopsession.cpp cpp/desktopsession.h)
target_link_libraries(sleepinhibitor_test PRIVATE Qt6::Widgets Qt6::DBus)
# Opt-in check of "Do not save passwords" against the real secret service: cmake --build build --target forget_passwords_test
add_executable(forget_passwords_test EXCLUDE_FROM_ALL tests/forget_passwords_test.cpp cpp/secretstore.cpp cpp/secretstore.h)
target_link_libraries(forget_passwords_test PRIVATE Qt6::Gui Qt6::DBus Qt6::Qml fileclaw_qml_bridge)
# Opt-in Settings → Debug check against tools/sftp-fixture.sh: cmake --build build --target debug_log_test
add_executable(debug_log_test EXCLUDE_FROM_ALL tests/debug_log_test.cpp)
target_link_libraries(debug_log_test PRIVATE Qt6::Gui Qt6::Qml fileclaw_qml_bridge)
# Opt-in View/Edit round trip against tools/sftp-fixture.sh: cmake --build build --target edit_roundtrip_test
add_executable(edit_roundtrip_test EXCLUDE_FROM_ALL tests/edit_roundtrip_test.cpp cpp/fileeditor.cpp cpp/fileeditor.h)
target_link_libraries(edit_roundtrip_test PRIVATE Qt6::Widgets Qt6::Qml Qt6::Test KF6::KIOGui KF6::Service fileclaw_qml_bridge)
# Opt-in queue actions against tools/sftp-fixture.sh
add_executable(queue_actions_test EXCLUDE_FROM_ALL tests/queue_actions_test.cpp)
target_link_libraries(queue_actions_test PRIVATE Qt6::Gui Qt6::Qml Qt6::Test fileclaw_qml_bridge)
# Standalone QML-to-Rust round trip. No server or desktop services required.
add_executable(desktop_bridge_test EXCLUDE_FROM_ALL tests/desktop_bridge_test.cpp)
target_link_libraries(desktop_bridge_test PRIVATE Qt6::Qml fileclaw_qml_bridge)
# QML tests with the Rust bridge linked in: cmake --build build --target qml_tests && build/qml_tests
add_executable(qml_tests EXCLUDE_FROM_ALL tests/qml_tests.cpp)
target_compile_definitions(qml_tests PRIVATE QUICK_TEST_SOURCE_DIR="${CMAKE_CURRENT_SOURCE_DIR}/tests")
target_link_libraries(qml_tests PRIVATE Qt6::QuickTest Qt6::Quick fileclaw_qml_bridge)
# Production file-list sorting benchmark: cmake --build build --target sort_bench
add_executable(sort_bench EXCLUDE_FROM_ALL tools/sort-bench/production.cpp)
target_compile_definitions(sort_bench PRIVATE SORT_BENCH_DIR="${CMAKE_CURRENT_SOURCE_DIR}/tools/sort-bench")
target_link_libraries(sort_bench PRIVATE Qt6::Quick fileclaw_qml_bridge)
# The production file-list path against a temporary local folder: cmake --build build --target file_list_model_test
add_executable(file_list_model_test EXCLUDE_FROM_ALL tests/file_list_model_test.cpp)
target_compile_definitions(file_list_model_test PRIVATE QML_DIR="${CMAKE_CURRENT_SOURCE_DIR}/qml")
target_link_libraries(file_list_model_test PRIVATE Qt6::Quick Qt6::Test fileclaw_qml_bridge)
