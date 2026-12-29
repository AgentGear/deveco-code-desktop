use std::collections::BTreeSet;
use std::env;

use crate::analysis::{CompletionItem, CompletionKind};

const MAX_CMAKE_COMPLETIONS: usize = 200;
const MAX_TRACKED_CMAKE_ARGUMENTS: usize = 128;

const CMAKE_COMMANDS: &[&str] = &[
    "add_compile_definitions",
    "add_compile_options",
    "add_custom_command",
    "add_custom_target",
    "add_definitions",
    "add_dependencies",
    "add_executable",
    "add_library",
    "add_link_options",
    "add_subdirectory",
    "add_test",
    "aux_source_directory",
    "break",
    "build_command",
    "cmake_host_system_information",
    "cmake_language",
    "cmake_minimum_required",
    "cmake_parse_arguments",
    "cmake_path",
    "cmake_policy",
    "configure_file",
    "continue",
    "create_test_sourcelist",
    "ctest_build",
    "ctest_configure",
    "ctest_coverage",
    "ctest_empty_binary_directory",
    "ctest_memcheck",
    "ctest_read_custom_files",
    "ctest_run_script",
    "ctest_sleep",
    "ctest_start",
    "ctest_submit",
    "ctest_test",
    "ctest_update",
    "ctest_upload",
    "define_property",
    "else",
    "elseif",
    "enable_language",
    "enable_testing",
    "endforeach",
    "endfunction",
    "endif",
    "endmacro",
    "endwhile",
    "execute_process",
    "export",
    "file",
    "find_file",
    "find_library",
    "find_package",
    "find_path",
    "find_program",
    "foreach",
    "function",
    "get_cmake_property",
    "get_directory_property",
    "get_filename_component",
    "get_property",
    "get_source_file_property",
    "get_target_property",
    "get_test_property",
    "if",
    "include",
    "include_directories",
    "include_guard",
    "install",
    "link_directories",
    "list",
    "load_cache",
    "macro",
    "mark_as_advanced",
    "math",
    "message",
    "option",
    "project",
    "remove_definitions",
    "return",
    "separate_arguments",
    "set",
    "set_directory_properties",
    "set_property",
    "set_source_files_properties",
    "set_target_properties",
    "set_tests_properties",
    "source_group",
    "string",
    "target_compile_definitions",
    "target_compile_features",
    "target_compile_options",
    "target_include_directories",
    "target_link_directories",
    "target_link_libraries",
    "target_link_options",
    "target_precompile_headers",
    "target_sources",
    "try_compile",
    "try_run",
    "unset",
    "variable_watch",
    "while",
];

const CMAKE_VARIABLES: &[&str] = &[
    "ALLOW_DUPLICATE_CUSTOM_TARGETS",
    "APPLE",
    "BUILD_SHARED_LIBS",
    "CMAKE_ANDROID_API",
    "CMAKE_ANDROID_ARCH_ABI",
    "CMAKE_ANDROID_NDK",
    "CMAKE_ANDROID_STL_TYPE",
    "CMAKE_ARCHIVE_OUTPUT_DIRECTORY",
    "CMAKE_BINARY_DIR",
    "CMAKE_BUILD_TYPE",
    "CMAKE_C_COMPILER",
    "CMAKE_C_COMPILER_ID",
    "CMAKE_C_COMPILER_VERSION",
    "CMAKE_C_FLAGS",
    "CMAKE_C_STANDARD",
    "CMAKE_C_STANDARD_REQUIRED",
    "CMAKE_CONFIGURATION_TYPES",
    "CMAKE_CROSSCOMPILING",
    "CMAKE_CURRENT_BINARY_DIR",
    "CMAKE_CURRENT_FUNCTION",
    "CMAKE_CURRENT_FUNCTION_LIST_DIR",
    "CMAKE_CURRENT_LIST_DIR",
    "CMAKE_CURRENT_LIST_FILE",
    "CMAKE_CURRENT_LIST_LINE",
    "CMAKE_CURRENT_SOURCE_DIR",
    "CMAKE_CXX_COMPILER",
    "CMAKE_CXX_COMPILER_ID",
    "CMAKE_CXX_COMPILER_VERSION",
    "CMAKE_CXX_FLAGS",
    "CMAKE_CXX_STANDARD",
    "CMAKE_CXX_STANDARD_REQUIRED",
    "CMAKE_DEBUG_POSTFIX",
    "CMAKE_EXECUTABLE_SUFFIX",
    "CMAKE_EXPORT_COMPILE_COMMANDS",
    "CMAKE_FIND_ROOT_PATH",
    "CMAKE_GENERATOR",
    "CMAKE_HOST_APPLE",
    "CMAKE_HOST_SYSTEM_NAME",
    "CMAKE_HOST_SYSTEM_PROCESSOR",
    "CMAKE_HOST_SYSTEM_VERSION",
    "CMAKE_HOST_UNIX",
    "CMAKE_HOST_WIN32",
    "CMAKE_INSTALL_PREFIX",
    "CMAKE_LIBRARY_OUTPUT_DIRECTORY",
    "CMAKE_MAKE_PROGRAM",
    "CMAKE_MODULE_PATH",
    "CMAKE_MSVC_RUNTIME_LIBRARY",
    "CMAKE_OBJC_STANDARD",
    "CMAKE_OBJCXX_STANDARD",
    "CMAKE_POSITION_INDEPENDENT_CODE",
    "CMAKE_PREFIX_PATH",
    "CMAKE_PROJECT_DESCRIPTION",
    "CMAKE_PROJECT_HOMEPAGE_URL",
    "CMAKE_PROJECT_NAME",
    "CMAKE_PROJECT_VERSION",
    "CMAKE_RUNTIME_OUTPUT_DIRECTORY",
    "CMAKE_SHARED_LIBRARY_SUFFIX",
    "CMAKE_SIZEOF_VOID_P",
    "CMAKE_SOURCE_DIR",
    "CMAKE_STATIC_LIBRARY_SUFFIX",
    "CMAKE_SYSROOT",
    "CMAKE_SYSTEM_NAME",
    "CMAKE_SYSTEM_PROCESSOR",
    "CMAKE_SYSTEM_VERSION",
    "CMAKE_TOOLCHAIN_FILE",
    "CMAKE_VERBOSE_MAKEFILE",
    "CMAKE_VERSION",
    "CMAKE_VISIBILITY_INLINES_HIDDEN",
    "CMAKE_WINDOWS_EXPORT_ALL_SYMBOLS",
    "MSVC",
    "MSVC_VERSION",
    "PROJECT_BINARY_DIR",
    "PROJECT_DESCRIPTION",
    "PROJECT_HOMEPAGE_URL",
    "PROJECT_NAME",
    "PROJECT_SOURCE_DIR",
    "PROJECT_VERSION",
    "PROJECT_VERSION_MAJOR",
    "PROJECT_VERSION_MINOR",
    "PROJECT_VERSION_PATCH",
    "PROJECT_VERSION_TWEAK",
    "UNIX",
    "WIN32",
];

const CMAKE_PROPERTIES: &[&str] = &[
    "ALIASED_TARGET",
    "AUTOMOC",
    "AUTORCC",
    "AUTOUIC",
    "BINARY_DIR",
    "BUILD_WITH_INSTALL_RPATH",
    "COMPILE_DEFINITIONS",
    "COMPILE_FEATURES",
    "COMPILE_FLAGS",
    "COMPILE_OPTIONS",
    "CXX_STANDARD",
    "CXX_STANDARD_REQUIRED",
    "DEBUG_POSTFIX",
    "DEFINE_SYMBOL",
    "ENABLE_EXPORTS",
    "FRAMEWORK",
    "IMPORTED",
    "IMPORTED_CONFIGURATIONS",
    "IMPORTED_IMPLIB",
    "IMPORTED_LOCATION",
    "IMPORTED_NO_SONAME",
    "IMPORTED_SONAME",
    "INSTALL_NAME_DIR",
    "INSTALL_RPATH",
    "INSTALL_RPATH_USE_LINK_PATH",
    "INTERFACE_COMPILE_DEFINITIONS",
    "INTERFACE_COMPILE_FEATURES",
    "INTERFACE_COMPILE_OPTIONS",
    "INTERFACE_INCLUDE_DIRECTORIES",
    "INTERFACE_LINK_DEPENDENCIES",
    "INTERFACE_LINK_DIRECTORIES",
    "INTERFACE_LINK_LIBRARIES",
    "INTERFACE_LINK_OPTIONS",
    "INTERFACE_POSITION_INDEPENDENT_CODE",
    "INTERFACE_SOURCES",
    "INTERFACE_SYSTEM_INCLUDE_DIRECTORIES",
    "LINK_DEPENDS",
    "LINK_FLAGS",
    "LINK_INTERFACE_LIBRARIES",
    "LINK_LIBRARIES",
    "LINK_OPTIONS",
    "LINKER_LANGUAGE",
    "LOCATION",
    "MACOSX_BUNDLE",
    "MACOSX_BUNDLE_INFO_PLIST",
    "NAME",
    "OUTPUT_NAME",
    "POSITION_INDEPENDENT_CODE",
    "PREFIX",
    "PRIVATE_HEADER",
    "PROJECT_LABEL",
    "PUBLIC_HEADER",
    "RESOURCE",
    "RUNTIME_OUTPUT_DIRECTORY",
    "SKIP_BUILD_RPATH",
    "SOURCES",
    "SOURCE_DIR",
    "STATIC_LIBRARY_FLAGS",
    "SUFFIX",
    "TYPE",
    "VERSION",
    "VISIBILITY_INLINES_HIDDEN",
    "WIN32_EXECUTABLE",
];

const CMAKE_MODULES: &[&str] = &[
    "AndroidNdkModules",
    "CMakePackageConfigHelpers",
    "CMakePrintHelpers",
    "CMakePushCheckState",
    "CTest",
    "CheckCCompilerFlag",
    "CheckCXXCompilerFlag",
    "CheckFunctionExists",
    "CheckIncludeFile",
    "CheckIncludeFileCXX",
    "CheckLibraryExists",
    "CheckSymbolExists",
    "CheckTypeSize",
    "ExternalProject",
    "FeatureSummary",
    "FetchContent",
    "FindALSA",
    "FindBLAS",
    "FindBoost",
    "FindCUDAToolkit",
    "FindEXPAT",
    "FindFreetype",
    "FindGLEW",
    "FindGit",
    "FindJPEG",
    "FindJNI",
    "FindLAPACK",
    "FindLibXml2",
    "FindLibXslt",
    "FindMPI",
    "FindOpenAL",
    "FindOpenGL",
    "FindOpenMP",
    "FindOpenSSL",
    "FindPNG",
    "FindPackageHandleStandardArgs",
    "FindPackageMessage",
    "FindPkgConfig",
    "FindProtobuf",
    "FindPython",
    "FindPython3",
    "FindSQLite3",
    "FindTIFF",
    "FindThreads",
    "FindVulkan",
    "FindZLIB",
    "GNUInstallDirs",
    "GenerateExportHeader",
    "GoogleTest",
    "InstallRequiredSystemLibraries",
    "ProcessorCount",
    "SelectLibraryConfigurations",
    "TestBigEndian",
    "UseJava",
    "UseSWIG",
    "WriteBasicConfigVersionFile",
    "WriteCompilerDetectionHeader",
];

const CMAKE_CONDITIONS: &[&str] = &[
    "AND",
    "COMMAND",
    "DEFINED",
    "EQUAL",
    "EXISTS",
    "FALSE",
    "GREATER",
    "GREATER_EQUAL",
    "IN_LIST",
    "IS_ABSOLUTE",
    "IS_DIRECTORY",
    "IS_NEWER_THAN",
    "IS_READABLE",
    "IS_SYMLINK",
    "IS_WRITABLE",
    "LESS",
    "LESS_EQUAL",
    "MATCHES",
    "NOT",
    "OFF",
    "ON",
    "OR",
    "PATH_EQUAL",
    "POLICY",
    "STREQUAL",
    "STRGREATER",
    "STRGREATER_EQUAL",
    "STRLESS",
    "STRLESS_EQUAL",
    "TARGET",
    "TEST",
    "TRUE",
    "VERSION_EQUAL",
    "VERSION_GREATER",
    "VERSION_GREATER_EQUAL",
    "VERSION_LESS",
    "VERSION_LESS_EQUAL",
];

const CMAKE_GENERATOR_EXPRESSIONS: &[&str] = &[
    "ANGLE-R",
    "BOOL",
    "BUILD_INTERFACE",
    "COMMA",
    "COMPILE_LANGUAGE",
    "COMPILE_LANG_AND_ID",
    "CONFIG",
    "CONFIGURATION",
    "C_COMPILER_ID",
    "C_COMPILER_VERSION",
    "CXX_COMPILER_ID",
    "CXX_COMPILER_VERSION",
    "GENEX_EVAL",
    "IF",
    "INSTALL_INTERFACE",
    "INSTALL_PREFIX",
    "JOIN",
    "LINK_LANGUAGE",
    "LINK_LANG_AND_ID",
    "LOWER_CASE",
    "PATH",
    "PLATFORM_ID",
    "REMOVE_DUPLICATES",
    "SEMICOLON",
    "SHELL_PATH",
    "STREQUAL",
    "STRING",
    "TARGET_BUNDLE_DIR",
    "TARGET_BUNDLE_DIR_NAME",
    "TARGET_BUNDLE_CONTENT_DIR",
    "TARGET_EXISTS",
    "TARGET_FILE",
    "TARGET_FILE_BASE_NAME",
    "TARGET_FILE_DIR",
    "TARGET_FILE_NAME",
    "TARGET_FILE_PREFIX",
    "TARGET_FILE_SUFFIX",
    "TARGET_GENEX_EVAL",
    "TARGET_LINKER_FILE",
    "TARGET_LINKER_FILE_DIR",
    "TARGET_LINKER_FILE_NAME",
    "TARGET_NAME",
    "TARGET_NAME_IF_EXISTS",
    "TARGET_OBJECTS",
    "TARGET_PDB_FILE",
    "TARGET_PDB_FILE_DIR",
    "TARGET_PDB_FILE_NAME",
    "TARGET_POLICY",
    "TARGET_PROPERTY",
    "TARGET_RUNTIME_DLL_DIRS",
    "TARGET_RUNTIME_DLLS",
    "TARGET_SONAME_FILE",
    "TARGET_SONAME_FILE_DIR",
    "TARGET_SONAME_FILE_NAME",
    "UPPER_CASE",
    "VERSION_GREATER",
    "VERSION_GREATER_EQUAL",
    "VERSION_LESS",
    "VERSION_LESS_EQUAL",
];

const CMAKE_CACHE_KEYWORDS: &[&str] = &["CACHE", "FORCE", "PARENT_SCOPE"];
const CMAKE_PROJECT_KEYWORDS: &[&str] = &["DESCRIPTION", "HOMEPAGE_URL", "LANGUAGES", "VERSION"];
const CMAKE_LIBRARY_KEYWORDS: &[&str] = &[
    "ALIAS",
    "EXCLUDE_FROM_ALL",
    "GLOBAL",
    "IMPORTED",
    "INTERFACE",
    "MODULE",
    "OBJECT",
    "SHARED",
    "STATIC",
];
const CMAKE_EXECUTABLE_KEYWORDS: &[&str] = &[
    "ALIAS",
    "EXCLUDE_FROM_ALL",
    "GLOBAL",
    "IMPORTED",
    "MACOSX_BUNDLE",
    "WIN32",
];
const CMAKE_LINK_KEYWORDS: &[&str] = &[
    "DEBUG",
    "GENERAL",
    "INTERFACE",
    "LINK_INTERFACE_LIBRARIES",
    "LINK_PRIVATE",
    "LINK_PUBLIC",
    "OPTIMIZED",
    "PRIVATE",
    "PUBLIC",
];
const CMAKE_SCOPE_KEYWORDS: &[&str] = &["INTERFACE", "PRIVATE", "PUBLIC"];
const CMAKE_INCLUDE_KEYWORDS: &[&str] = &[
    "AFTER",
    "BEFORE",
    "INTERFACE",
    "PRIVATE",
    "PUBLIC",
    "SYSTEM",
];
const CMAKE_PACKAGE_KEYWORDS: &[&str] = &[
    "COMPONENTS",
    "CONFIG",
    "EXACT",
    "MODULE",
    "NAMES",
    "NO_MODULE",
    "OPTIONAL_COMPONENTS",
    "QUIET",
    "REQUIRED",
];
const CMAKE_FIND_KEYWORDS: &[&str] = &[
    "DOC",
    "ENV",
    "HINTS",
    "NAMES",
    "NO_CACHE",
    "NO_DEFAULT_PATH",
    "NO_PACKAGE_ROOT_PATH",
    "NO_SYSTEM_ENVIRONMENT_PATH",
    "PATH",
    "PATH_SUFFIXES",
    "PATHS",
    "REGISTRY_VIEW",
    "REQUIRED",
    "VALIDATOR",
];
const CMAKE_LIST_OPERATORS: &[&str] = &[
    "APPEND",
    "FILTER",
    "FIND",
    "GET",
    "INSERT",
    "JOIN",
    "LENGTH",
    "POP_BACK",
    "POP_FRONT",
    "PREPEND",
    "REMOVE_AT",
    "REMOVE_DUPLICATES",
    "REMOVE_ITEM",
    "REPLACE",
    "REVERSE",
    "SORT",
    "SUBLIST",
    "TRANSFORM",
];
const CMAKE_STRING_OPERATORS: &[&str] = &[
    "APPEND",
    "ASCII",
    "COMPARE",
    "CONCAT",
    "CONFIGURE",
    "FIND",
    "GENEX_STRIP",
    "HEX",
    "JOIN",
    "JSON",
    "LENGTH",
    "MAKE_C_IDENTIFIER",
    "PREPEND",
    "RANDOM",
    "REGEX",
    "REPEAT",
    "REPLACE",
    "REVERSE",
    "SHA1",
    "SHA224",
    "SHA256",
    "SHA384",
    "SHA512",
    "STRIP",
    "SUBSTRING",
    "TIMESTAMP",
    "TOLOWER",
    "TOUPPER",
    "UUID",
];
const CMAKE_FILE_OPERATORS: &[&str] = &[
    "APPEND",
    "ARCHIVE_CREATE",
    "ARCHIVE_EXTRACT",
    "CHMOD",
    "CHMOD_RECURSE",
    "CONFIGURE",
    "COPY",
    "COPY_FILE",
    "CREATE_LINK",
    "DOWNLOAD",
    "GENERATE",
    "GET_RUNTIME_DEPENDENCIES",
    "GLOB",
    "GLOB_RECURSE",
    "INSTALL",
    "LOCK",
    "MAKE_DIRECTORY",
    "READ",
    "READ_SYMLINK",
    "REAL_PATH",
    "RELATIVE_PATH",
    "REMOVE",
    "REMOVE_RECURSE",
    "RENAME",
    "RENAME_MOVE",
    "SIZE",
    "STRINGS",
    "TIMESTAMP",
    "TOUCH",
    "TOUCH_NOCREATE",
    "UPLOAD",
    "WRITE",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CmakeTokenKind {
    Word,
    Quoted,
    Bracket,
    LeftParen,
    RightParen,
    Comment,
}

#[derive(Clone, Copy, Debug)]
struct CmakeToken {
    kind: CmakeTokenKind,
    start: usize,
    end: usize,
    closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CmakeVariableNamespace {
    Normal,
    Cache,
    Environment,
}

#[derive(Clone, Copy, Debug)]
struct CmakeVariableFrame {
    content_start: usize,
    namespace: CmakeVariableNamespace,
}

#[derive(Clone, Copy, Debug, Default)]
struct CmakeExpressionContext {
    variable: Option<CmakeVariableFrame>,
    generator: Option<usize>,
}

#[derive(Clone, Debug, Default)]
struct CmakeDefinitions {
    commands: BTreeSet<String>,
    variables: BTreeSet<String>,
    targets: BTreeSet<String>,
}

#[derive(Clone, Debug)]
struct CmakeCallState {
    depth: usize,
    command: Option<String>,
    arguments: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CmakePrefixMatch {
    CaseInsensitive,
    CaseSensitive,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmakeFileCandidate {
    pub path: String,
    pub is_directory: bool,
}

pub fn complete_cmake(source: &str, cursor: usize, explicit: bool) -> Vec<CompletionItem> {
    complete_cmake_internal(source, cursor, explicit, &[])
}

pub fn complete_cmake_with_files(
    source: &str,
    cursor: usize,
    explicit: bool,
    files: &[CmakeFileCandidate],
) -> Vec<CompletionItem> {
    complete_cmake_internal(source, cursor, explicit, files)
}

fn complete_cmake_internal(
    source: &str,
    cursor: usize,
    explicit: bool,
    files: &[CmakeFileCandidate],
) -> Vec<CompletionItem> {
    if cursor > source.len() || !source.is_char_boundary(cursor) {
        return Vec::new();
    }
    let tokens = cmake_tokens(source);
    if tokens
        .iter()
        .any(|token| is_hard_opaque_token_at(*token, cursor))
    {
        return Vec::new();
    }
    let definitions = collect_cmake_definitions(source, &tokens, cursor);
    let expressions = scan_cmake_expressions(source, &tokens, cursor);
    if let Some(frame) = expressions.variable {
        return complete_cmake_variable(source, cursor, explicit, frame, &definitions);
    }
    if let Some(content_start) = expressions.generator {
        return complete_cmake_generator(source, cursor, explicit, content_start);
    }
    if tokens
        .iter()
        .any(|token| is_inside_closed_quote(*token, cursor))
    {
        return Vec::new();
    }
    let state = inspect_cmake_call(source, &tokens, cursor);
    if state.depth == 0 {
        if tokens
            .iter()
            .any(|token| is_active_unclosed_quote(*token, cursor))
        {
            return Vec::new();
        }
        return complete_cmake_commands(source, cursor, explicit, &tokens, &definitions);
    }
    complete_cmake_arguments(
        source,
        cursor,
        explicit,
        &tokens,
        &state,
        &definitions,
        files,
    )
}

fn complete_cmake_variable(
    source: &str,
    cursor: usize,
    explicit: bool,
    frame: CmakeVariableFrame,
    definitions: &CmakeDefinitions,
) -> Vec<CompletionItem> {
    let Some(prefix) = source.get(frame.content_start..cursor) else {
        return Vec::new();
    };
    if !prefix.bytes().all(is_cmake_variable_character) || (!explicit && prefix.is_empty()) {
        return Vec::new();
    }
    let mut completions = Vec::new();
    let mut seen = BTreeSet::new();
    match frame.namespace {
        CmakeVariableNamespace::Environment => {
            let mut names = env::vars_os()
                .filter_map(|(name, _)| name.into_string().ok())
                .filter(|name| name.starts_with(prefix))
                .collect::<Vec<_>>();
            names.sort();
            names.dedup();
            for name in &names {
                push_cmake_completion(
                    &mut completions,
                    &mut seen,
                    name,
                    "环境变量",
                    CompletionKind::Variable,
                    prefix,
                    frame.content_start,
                    cursor,
                    CmakePrefixMatch::CaseSensitive,
                );
            }
        }
        CmakeVariableNamespace::Normal | CmakeVariableNamespace::Cache => {
            for name in &definitions.variables {
                push_cmake_completion(
                    &mut completions,
                    &mut seen,
                    name,
                    "当前 CMake 文件变量",
                    CompletionKind::Variable,
                    prefix,
                    frame.content_start,
                    cursor,
                    CmakePrefixMatch::CaseSensitive,
                );
            }
            for name in CMAKE_VARIABLES {
                push_cmake_completion(
                    &mut completions,
                    &mut seen,
                    name,
                    "CMake 变量",
                    CompletionKind::Variable,
                    prefix,
                    frame.content_start,
                    cursor,
                    CmakePrefixMatch::CaseSensitive,
                );
            }
        }
    }
    completions
}

fn complete_cmake_generator(
    source: &str,
    cursor: usize,
    explicit: bool,
    content_start: usize,
) -> Vec<CompletionItem> {
    let Some(prefix) = source.get(content_start..cursor) else {
        return Vec::new();
    };
    if let Some((_, property_prefix)) = target_property_generator(prefix) {
        if !property_prefix.bytes().all(is_cmake_property_character)
            || (!explicit && property_prefix.is_empty())
        {
            return Vec::new();
        }
        let replacement_start = cursor - property_prefix.len();
        let mut completions = Vec::new();
        let mut seen = BTreeSet::new();
        add_cmake_properties(
            &mut completions,
            &mut seen,
            "CMake 目标属性",
            property_prefix,
            replacement_start,
            cursor,
        );
        return completions;
    }
    if !prefix.bytes().all(is_cmake_generator_character) || (!explicit && prefix.is_empty()) {
        return Vec::new();
    }
    let mut completions = Vec::new();
    let mut seen = BTreeSet::new();
    for name in CMAKE_GENERATOR_EXPRESSIONS {
        push_cmake_completion(
            &mut completions,
            &mut seen,
            name,
            "CMake 生成器表达式",
            CompletionKind::Keyword,
            prefix,
            content_start,
            cursor,
            CmakePrefixMatch::CaseInsensitive,
        );
    }
    completions
}

fn complete_cmake_commands(
    source: &str,
    cursor: usize,
    explicit: bool,
    tokens: &[CmakeToken],
    definitions: &CmakeDefinitions,
) -> Vec<CompletionItem> {
    let Some((replacement_start, prefix)) =
        active_cmake_prefix(source, tokens, cursor, is_cmake_command_character)
    else {
        return Vec::new();
    };
    if !explicit && prefix.is_empty() {
        return Vec::new();
    }
    let mut completions = Vec::new();
    let mut seen = BTreeSet::new();
    for name in &definitions.commands {
        push_cmake_completion(
            &mut completions,
            &mut seen,
            name,
            "当前 CMake 文件函数或宏",
            CompletionKind::Command,
            prefix,
            replacement_start,
            cursor,
            CmakePrefixMatch::CaseInsensitive,
        );
    }
    for name in CMAKE_COMMANDS {
        push_cmake_completion(
            &mut completions,
            &mut seen,
            name,
            "CMake 命令",
            CompletionKind::Command,
            prefix,
            replacement_start,
            cursor,
            CmakePrefixMatch::CaseInsensitive,
        );
    }
    completions
}

fn complete_cmake_arguments(
    source: &str,
    cursor: usize,
    explicit: bool,
    tokens: &[CmakeToken],
    state: &CmakeCallState,
    definitions: &CmakeDefinitions,
    files: &[CmakeFileCandidate],
) -> Vec<CompletionItem> {
    let Some(command) = state.command.as_deref() else {
        return Vec::new();
    };
    let Some((replacement_start, prefix, quoted)) =
        active_cmake_argument_prefix(source, tokens, cursor)
    else {
        return Vec::new();
    };
    if !explicit && prefix.is_empty() {
        return Vec::new();
    }
    let lower_command = command.to_ascii_lowercase();
    let argument_index = state.arguments.len();
    let path_like = cmake_path_like_prefix(prefix);
    let file_context = !files.is_empty()
        && (path_like || cmake_file_argument_context(&lower_command, argument_index));
    let directories_only =
        file_context && cmake_directory_argument_context(&lower_command, argument_index);
    if quoted {
        if !file_context {
            return Vec::new();
        }
        let mut completions = Vec::new();
        let mut seen = BTreeSet::new();
        add_cmake_files(
            &mut completions,
            &mut seen,
            files,
            prefix,
            replacement_start,
            cursor,
            directories_only,
        );
        return completions;
    }
    let previous_argument = state.arguments.last().map(String::as_str);
    let module_context =
        matches!(lower_command.as_str(), "include" | "find_package") && argument_index == 0;
    let target_condition = lower_command == "if"
        && previous_argument.is_some_and(|argument| argument.eq_ignore_ascii_case("TARGET"));
    let variable_condition = lower_command == "if"
        && previous_argument.is_some_and(|argument| argument.eq_ignore_ascii_case("DEFINED"));
    let foreach_variables = lower_command == "foreach"
        && previous_argument.is_some_and(|argument| argument.eq_ignore_ascii_case("LISTS"));
    let list_variable = lower_command == "list"
        && argument_index == 1
        && previous_argument.is_some_and(|argument| {
            CMAKE_LIST_OPERATORS
                .iter()
                .any(|operator| argument.eq_ignore_ascii_case(operator))
        });
    let property_context =
        property_argument_context(&lower_command, &state.arguments, argument_index);
    let target_context = target_command(&lower_command, &state.arguments, argument_index)
        || target_condition
        || target_scope_argument(&lower_command, previous_argument);
    let variable_context = variable_condition || foreach_variables || list_variable;
    let keywords = command_keywords(&lower_command);
    let mut completions = Vec::new();
    let mut seen = BTreeSet::new();

    if module_context {
        add_cmake_modules(
            &mut completions,
            &mut seen,
            prefix,
            replacement_start,
            cursor,
            lower_command == "find_package",
        );
    }
    if property_context {
        add_cmake_properties(
            &mut completions,
            &mut seen,
            "CMake 属性",
            prefix,
            replacement_start,
            cursor,
        );
    }
    if target_context {
        add_cmake_targets(
            &mut completions,
            &mut seen,
            definitions,
            prefix,
            replacement_start,
            cursor,
        );
    }
    if variable_context {
        add_cmake_variables(
            &mut completions,
            &mut seen,
            definitions,
            prefix,
            replacement_start,
            cursor,
        );
    }
    add_cmake_keywords(
        &mut completions,
        &mut seen,
        keywords,
        prefix,
        replacement_start,
        cursor,
    );
    if file_context {
        add_cmake_files(
            &mut completions,
            &mut seen,
            files,
            prefix,
            replacement_start,
            cursor,
            directories_only,
        );
    }
    completions
}

fn add_cmake_modules(
    completions: &mut Vec<CompletionItem>,
    seen: &mut BTreeSet<String>,
    prefix: &str,
    replacement_start: usize,
    cursor: usize,
    for_find_package: bool,
) {
    for name in CMAKE_MODULES {
        let name = if for_find_package {
            let Some(package) = name.strip_prefix("Find") else {
                continue;
            };
            package
        } else {
            name
        };
        push_cmake_completion(
            completions,
            seen,
            name,
            "CMake 模块",
            CompletionKind::ModulePath,
            prefix,
            replacement_start,
            cursor,
            CmakePrefixMatch::CaseInsensitive,
        );
    }
}

fn add_cmake_keywords(
    completions: &mut Vec<CompletionItem>,
    seen: &mut BTreeSet<String>,
    keywords: &[&str],
    prefix: &str,
    replacement_start: usize,
    cursor: usize,
) {
    for name in keywords {
        push_cmake_completion(
            completions,
            seen,
            name,
            "CMake 关键字",
            CompletionKind::Keyword,
            prefix,
            replacement_start,
            cursor,
            CmakePrefixMatch::CaseInsensitive,
        );
    }
}

fn add_cmake_properties(
    completions: &mut Vec<CompletionItem>,
    seen: &mut BTreeSet<String>,
    detail: &str,
    prefix: &str,
    replacement_start: usize,
    cursor: usize,
) {
    for name in CMAKE_PROPERTIES {
        push_cmake_completion(
            completions,
            seen,
            name,
            detail,
            CompletionKind::Property,
            prefix,
            replacement_start,
            cursor,
            CmakePrefixMatch::CaseInsensitive,
        );
    }
}

fn add_cmake_targets(
    completions: &mut Vec<CompletionItem>,
    seen: &mut BTreeSet<String>,
    definitions: &CmakeDefinitions,
    prefix: &str,
    replacement_start: usize,
    cursor: usize,
) {
    for name in &definitions.targets {
        push_cmake_completion(
            completions,
            seen,
            name,
            "当前 CMake 文件目标",
            CompletionKind::Symbol,
            prefix,
            replacement_start,
            cursor,
            CmakePrefixMatch::CaseInsensitive,
        );
    }
}

fn add_cmake_variables(
    completions: &mut Vec<CompletionItem>,
    seen: &mut BTreeSet<String>,
    definitions: &CmakeDefinitions,
    prefix: &str,
    replacement_start: usize,
    cursor: usize,
) {
    for name in &definitions.variables {
        push_cmake_completion(
            completions,
            seen,
            name,
            "当前 CMake 文件变量",
            CompletionKind::Variable,
            prefix,
            replacement_start,
            cursor,
            CmakePrefixMatch::CaseSensitive,
        );
    }
    for name in CMAKE_VARIABLES {
        push_cmake_completion(
            completions,
            seen,
            name,
            "CMake 变量",
            CompletionKind::Variable,
            prefix,
            replacement_start,
            cursor,
            CmakePrefixMatch::CaseSensitive,
        );
    }
}

fn add_cmake_files(
    completions: &mut Vec<CompletionItem>,
    seen: &mut BTreeSet<String>,
    files: &[CmakeFileCandidate],
    prefix: &str,
    replacement_start: usize,
    cursor: usize,
    directories_only: bool,
) {
    let mut matches = files
        .iter()
        .filter_map(|candidate| {
            if candidate.path.is_empty() || (directories_only && !candidate.is_directory) {
                return None;
            }
            let label = if candidate.is_directory && !candidate.path.ends_with('/') {
                format!("{}/", candidate.path)
            } else {
                candidate.path.clone()
            };
            label
                .starts_with(prefix)
                .then_some((label, candidate.is_directory))
        })
        .collect::<Vec<_>>();
    matches.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
    for (label, is_directory) in &matches {
        push_cmake_completion(
            completions,
            seen,
            label,
            if *is_directory {
                "CMake 目录"
            } else {
                "CMake 文件"
            },
            CompletionKind::Path,
            prefix,
            replacement_start,
            cursor,
            CmakePrefixMatch::CaseSensitive,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn push_cmake_completion(
    completions: &mut Vec<CompletionItem>,
    seen: &mut BTreeSet<String>,
    label: &str,
    detail: &str,
    kind: CompletionKind,
    prefix: &str,
    replacement_start: usize,
    cursor: usize,
    prefix_match: CmakePrefixMatch,
) {
    if completions.len() >= MAX_CMAKE_COMPLETIONS {
        return;
    }
    let matches = match prefix_match {
        CmakePrefixMatch::CaseInsensitive => {
            let label = label.to_ascii_lowercase();
            let prefix = prefix.to_ascii_lowercase();
            label.starts_with(&prefix)
        }
        CmakePrefixMatch::CaseSensitive => label.starts_with(prefix),
    };
    if !matches {
        return;
    }
    let key = match prefix_match {
        CmakePrefixMatch::CaseInsensitive => format!("i:{}", label.to_ascii_lowercase()),
        CmakePrefixMatch::CaseSensitive => format!("s:{label}"),
    };
    if !seen.insert(key) {
        return;
    }
    completions.push(CompletionItem {
        label: label.to_owned(),
        insert_text: label.to_owned(),
        detail: detail.to_owned(),
        kind,
        replacement_start,
        replacement_end: cursor,
    });
}

fn command_keywords(command: &str) -> &'static [&'static str] {
    match command {
        "if" | "elseif" | "while" => CMAKE_CONDITIONS,
        "set" => CMAKE_CACHE_KEYWORDS,
        "unset" => &["CACHE", "PARENT_SCOPE"],
        "project" => CMAKE_PROJECT_KEYWORDS,
        "add_library" => CMAKE_LIBRARY_KEYWORDS,
        "add_executable" => CMAKE_EXECUTABLE_KEYWORDS,
        "target_link_libraries" => CMAKE_LINK_KEYWORDS,
        "target_compile_definitions"
        | "target_compile_features"
        | "target_compile_options"
        | "target_link_options"
        | "target_precompile_headers" => CMAKE_SCOPE_KEYWORDS,
        "target_include_directories" | "target_link_directories" => CMAKE_INCLUDE_KEYWORDS,
        "target_sources" => &[
            "BASE_DIRS",
            "FILE_SET",
            "FILES",
            "HEADERS",
            "INTERFACE",
            "PRIVATE",
            "PUBLIC",
            "TYPE",
        ],
        "define_property" => &[
            "BRIEF_DOCS",
            "CACHED_VARIABLE",
            "DIRECTORY",
            "FULL_DOCS",
            "GLOBAL",
            "INHERITED",
            "INITIALIZE_FROM_VARIABLE",
            "PROPERTY",
            "SOURCE",
            "TARGET",
            "TEST",
            "VARIABLE",
        ],
        "get_property" => &[
            "BRIEF_DOCS",
            "CACHE",
            "DEFINED",
            "DIRECTORY",
            "FULL_DOCS",
            "GLOBAL",
            "INSTALL",
            "PROPERTY",
            "SET",
            "SOURCE",
            "TARGET",
            "TEST",
            "VARIABLE",
        ],
        "set_property" => &[
            "APPEND",
            "APPEND_STRING",
            "CACHE",
            "DIRECTORY",
            "GLOBAL",
            "INSTALL",
            "PROPERTY",
            "SOURCE",
            "TARGET",
            "TEST",
            "VARIABLE",
        ],
        "set_target_properties"
        | "set_directory_properties"
        | "set_source_files_properties"
        | "set_tests_properties" => &["PROPERTIES"],
        "get_directory_property" => &["DEFINITION", "DIRECTORY"],
        "find_package" => CMAKE_PACKAGE_KEYWORDS,
        "find_file" | "find_library" | "find_path" | "find_program" => CMAKE_FIND_KEYWORDS,
        "include" => &["NO_POLICY_SCOPE", "OPTIONAL", "RESULT_VARIABLE"],
        "add_subdirectory" => &["EXCLUDE_FROM_ALL", "SYSTEM"],
        "foreach" => &["IN", "ITEMS", "LISTS", "RANGE", "ZIP_LISTS"],
        "list" => CMAKE_LIST_OPERATORS,
        "string" => CMAKE_STRING_OPERATORS,
        "file" => CMAKE_FILE_OPERATORS,
        "cmake_minimum_required" => &["FATAL_ERROR", "VERSION"],
        "cmake_policy" => &["GET", "NEW", "OLD", "POP", "PUSH", "SET", "VERSION"],
        "configure_file" => &[
            "@ONLY",
            "COPYONLY",
            "ESCAPE_QUOTES",
            "NEWLINE_STYLE",
            "NO_SOURCE_PERMISSIONS",
            "USE_SOURCE_PERMISSIONS",
        ],
        "return" => &["PROPAGATE"],
        "install" => &[
            "ARCHIVE",
            "COMPONENT",
            "CONFIGURATIONS",
            "DESTINATION",
            "DIRECTORY",
            "EXCLUDE_FROM_ALL",
            "EXPORT",
            "FILES",
            "FILES_MATCHING",
            "FRAMEWORK",
            "LIBRARY",
            "NAMELINK_COMPONENT",
            "NAMELINK_ONLY",
            "NAMELINK_SKIP",
            "OPTIONAL",
            "PATTERN",
            "PERMISSIONS",
            "PROGRAMS",
            "RENAME",
            "RUNTIME",
            "SCRIPT",
            "TARGETS",
            "USE_SOURCE_PERMISSIONS",
        ],
        _ => &[],
    }
}

fn target_command(command: &str, arguments: &[String], argument_index: usize) -> bool {
    if matches!(
        command,
        "target_compile_definitions"
            | "target_compile_features"
            | "target_compile_options"
            | "target_include_directories"
            | "target_link_directories"
            | "target_link_libraries"
            | "target_link_options"
            | "target_precompile_headers"
            | "target_sources"
    ) {
        return argument_index == 0;
    }
    match command {
        "get_target_property" => argument_index == 1,
        "set_target_properties" => !arguments
            .iter()
            .any(|argument| argument.eq_ignore_ascii_case("PROPERTIES")),
        _ => false,
    }
}

fn target_scope_argument(command: &str, previous_argument: Option<&str>) -> bool {
    matches!(command, "define_property" | "get_property" | "set_property")
        && previous_argument.is_some_and(|argument| argument.eq_ignore_ascii_case("TARGET"))
}

fn property_argument_context(command: &str, arguments: &[String], argument_index: usize) -> bool {
    if arguments.last().is_some_and(|argument| {
        argument.eq_ignore_ascii_case("PROPERTY") || argument.eq_ignore_ascii_case("PROPERTIES")
    }) {
        return true;
    }
    match command {
        "get_target_property" | "get_source_file_property" => argument_index == 2,
        "get_test_property" | "get_cmake_property" => argument_index == 1,
        "get_directory_property" => {
            let property_index = if arguments
                .get(1)
                .is_some_and(|argument| argument.eq_ignore_ascii_case("DIRECTORY"))
            {
                3
            } else {
                1
            };
            argument_index == property_index
        }
        "set_target_properties"
        | "set_directory_properties"
        | "set_source_files_properties"
        | "set_tests_properties" => {
            let Some(keyword_index) = arguments
                .iter()
                .position(|argument| argument.eq_ignore_ascii_case("PROPERTIES"))
            else {
                return false;
            };
            let property_index = keyword_index + 1;
            argument_index >= property_index && (argument_index - property_index).is_multiple_of(2)
        }
        _ => false,
    }
}

fn cmake_path_like_prefix(prefix: &str) -> bool {
    prefix.contains('/') || prefix.contains('\\') || prefix.starts_with('.')
}

fn cmake_directory_argument_context(command: &str, argument_index: usize) -> bool {
    match command {
        "add_subdirectory" => argument_index <= 1,
        "target_include_directories" | "target_link_directories" => argument_index >= 1,
        "include_directories" | "link_directories" => true,
        _ => false,
    }
}

fn cmake_file_argument_context(command: &str, argument_index: usize) -> bool {
    cmake_directory_argument_context(command, argument_index)
        || match command {
            "add_library"
            | "add_executable"
            | "target_sources"
            | "target_precompile_headers"
            | "target_link_libraries" => argument_index >= 1,
            "include" => argument_index == 0,
            "configure_file" => argument_index <= 1,
            "get_filename_component" => argument_index == 1,
            "file" => argument_index >= 1,
            _ => false,
        }
}

fn active_cmake_prefix<'a>(
    source: &'a str,
    tokens: &[CmakeToken],
    cursor: usize,
    valid_character: fn(u8) -> bool,
) -> Option<(usize, &'a str)> {
    let Some(token) = tokens.iter().rev().find(|token| {
        token.kind == CmakeTokenKind::Word && token.start < cursor && cursor <= token.end
    }) else {
        return source.get(cursor..cursor).map(|prefix| (cursor, prefix));
    };
    let prefix = source.get(token.start..cursor)?;
    if prefix.is_empty() || !prefix.bytes().all(valid_character) {
        return None;
    }
    Some((token.start, prefix))
}

fn active_cmake_argument_prefix<'a>(
    source: &'a str,
    tokens: &[CmakeToken],
    cursor: usize,
) -> Option<(usize, &'a str, bool)> {
    let Some(token) = tokens.iter().rev().find(|token| match token.kind {
        CmakeTokenKind::Word => token.start < cursor && cursor <= token.end,
        CmakeTokenKind::Quoted if !token.closed => token.start < cursor && cursor <= token.end,
        _ => false,
    }) else {
        return source
            .get(cursor..cursor)
            .map(|prefix| (cursor, prefix, false));
    };
    let quoted = token.kind == CmakeTokenKind::Quoted;
    let start = if quoted { token.start + 1 } else { token.start };
    let prefix = source.get(start..cursor)?;
    if quoted {
        if prefix.contains(['\r', '\n']) {
            return None;
        }
    } else if prefix.is_empty() || !prefix.bytes().all(is_cmake_argument_character) {
        return None;
    }
    Some((start, prefix, quoted))
}

fn is_cmake_command_character(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn is_cmake_argument_character(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'+' | b'/' | b'\\' | b':')
}

fn is_cmake_variable_character(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'+')
}

fn is_cmake_generator_character(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_cmake_property_character(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.')
}

fn target_property_generator(prefix: &str) -> Option<(&str, &str)> {
    let (expression, arguments) = prefix.split_once(':')?;
    if !expression.eq_ignore_ascii_case("TARGET_PROPERTY") {
        return None;
    }
    let bytes = arguments.as_bytes();
    let mut nesting = Vec::new();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index = skip_cmake_escape(bytes, index);
            continue;
        }
        if bytes[index] == b'$' {
            if bytes.get(index + 1) == Some(&b'<') {
                nesting.push(b'<');
                index += 2;
                continue;
            }
            if bytes.get(index + 1) == Some(&b'{') {
                nesting.push(b'{');
                index += 2;
                continue;
            }
        }
        match bytes[index] {
            b'>' if nesting.last() == Some(&b'<') => {
                nesting.pop();
                index += 1;
            }
            b'{' if nesting.last() == Some(&b'{') => {
                nesting.push(b'{');
                index += 1;
            }
            b'}' if nesting.last() == Some(&b'{') => {
                nesting.pop();
                index += 1;
            }
            b',' if nesting.is_empty() => {
                let target = &arguments[..index];
                return (!target.is_empty()).then_some((target, &arguments[index + 1..]));
            }
            _ => index += 1,
        }
    }
    None
}

fn is_cmake_name(value: &str, valid_character: fn(u8) -> bool) -> bool {
    !value.is_empty() && value.bytes().all(valid_character)
}

fn is_hard_opaque_token_at(token: CmakeToken, cursor: usize) -> bool {
    token.start < cursor
        && match token.kind {
            CmakeTokenKind::Comment => cursor <= token.end,
            CmakeTokenKind::Bracket => {
                if token.closed {
                    cursor < token.end
                } else {
                    cursor <= token.end
                }
            }
            _ => false,
        }
}

fn is_inside_closed_quote(token: CmakeToken, cursor: usize) -> bool {
    token.kind == CmakeTokenKind::Quoted
        && token.closed
        && token.start < cursor
        && cursor < token.end
}

fn is_active_unclosed_quote(token: CmakeToken, cursor: usize) -> bool {
    token.kind == CmakeTokenKind::Quoted
        && !token.closed
        && token.start < cursor
        && cursor <= token.end
}

fn is_active_argument_token(token: CmakeToken, cursor: usize) -> bool {
    token.start < cursor
        && cursor <= token.end
        && (token.kind == CmakeTokenKind::Word
            || (token.kind == CmakeTokenKind::Quoted && !token.closed))
}

fn inspect_cmake_call(source: &str, tokens: &[CmakeToken], cursor: usize) -> CmakeCallState {
    let active_argument = tokens
        .iter()
        .rposition(|token| is_active_argument_token(*token, cursor));
    let mut depth = 0usize;
    let mut pending_command = None;
    let mut command = None;
    let mut arguments = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if token.start >= cursor {
            break;
        }
        if Some(index) == active_argument {
            continue;
        }
        if token.end > cursor {
            continue;
        }
        match token.kind {
            CmakeTokenKind::Word if depth == 0 => {
                pending_command = token_spelling(source, *token);
            }
            CmakeTokenKind::Quoted | CmakeTokenKind::Bracket if depth == 0 => {
                pending_command = None;
            }
            CmakeTokenKind::LeftParen => {
                if depth == 0 {
                    command = pending_command.take().map(|name| name.to_ascii_lowercase());
                    arguments.clear();
                }
                depth += 1;
            }
            CmakeTokenKind::RightParen => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        command = None;
                        arguments.clear();
                        pending_command = None;
                    }
                }
            }
            CmakeTokenKind::Word | CmakeTokenKind::Quoted | CmakeTokenKind::Bracket
                if depth == 1 =>
            {
                if arguments.len() < MAX_TRACKED_CMAKE_ARGUMENTS
                    && let Some(argument) = token_spelling(source, *token)
                {
                    arguments.push(argument);
                }
            }
            _ => {}
        }
    }
    CmakeCallState {
        depth,
        command,
        arguments,
    }
}

fn token_spelling(source: &str, token: CmakeToken) -> Option<String> {
    let raw = source.get(token.start..token.end)?;
    let value = match token.kind {
        CmakeTokenKind::Quoted if token.closed && raw.len() >= 2 => &raw[1..raw.len() - 1],
        CmakeTokenKind::Word | CmakeTokenKind::Quoted | CmakeTokenKind::Bracket => raw,
        CmakeTokenKind::LeftParen | CmakeTokenKind::RightParen | CmakeTokenKind::Comment => {
            return None;
        }
    };
    Some(value.chars().take(128).collect())
}

fn collect_cmake_definitions(
    source: &str,
    tokens: &[CmakeToken],
    cursor: usize,
) -> CmakeDefinitions {
    let mut definitions = CmakeDefinitions::default();
    let mut depth = 0usize;
    let mut pending_command = None;
    let mut call: Option<(String, Vec<String>)> = None;
    for token in tokens {
        if token.end > cursor {
            break;
        }
        match token.kind {
            CmakeTokenKind::Comment => {}
            CmakeTokenKind::Word if depth == 0 => {
                pending_command = token_spelling(source, *token);
            }
            CmakeTokenKind::Quoted | CmakeTokenKind::Bracket if depth == 0 => {
                pending_command = None;
            }
            CmakeTokenKind::LeftParen => {
                if depth == 0 {
                    call = pending_command
                        .take()
                        .map(|name| (name.to_ascii_lowercase(), Vec::new()));
                }
                depth += 1;
            }
            CmakeTokenKind::RightParen => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0
                        && let Some((command, arguments)) = call.take()
                    {
                        record_cmake_definition(&mut definitions, &command, &arguments);
                    }
                }
            }
            CmakeTokenKind::Word | CmakeTokenKind::Quoted | CmakeTokenKind::Bracket
                if depth == 1 =>
            {
                if let Some((_, arguments)) = call.as_mut()
                    && arguments.len() < 24
                    && let Some(argument) = token_spelling(source, *token)
                {
                    arguments.push(argument);
                }
            }
            _ => {}
        }
    }
    definitions
}

fn record_cmake_definition(
    definitions: &mut CmakeDefinitions,
    command: &str,
    arguments: &[String],
) {
    let Some(first) = arguments.first().map(String::as_str) else {
        return;
    };
    match command {
        "set" | "option" | "foreach" => {
            if is_cmake_name(first, is_cmake_variable_character) {
                definitions.variables.insert(first.to_owned());
            }
        }
        "unset" => {
            definitions.variables.remove(first);
        }
        "list"
            if arguments
                .get(1)
                .is_some_and(|name| is_cmake_name(name, is_cmake_variable_character))
                && matches!(
                    first.to_ascii_uppercase().as_str(),
                    "APPEND"
                        | "FILTER"
                        | "INSERT"
                        | "POP_BACK"
                        | "POP_FRONT"
                        | "PREPEND"
                        | "REMOVE_AT"
                        | "REMOVE_DUPLICATES"
                        | "REMOVE_ITEM"
                        | "REVERSE"
                        | "SORT"
                        | "SUBLIST"
                        | "TRANSFORM"
                ) =>
        {
            if let Some(name) = arguments.get(1) {
                definitions.variables.insert(name.clone());
            }
        }
        "project" => {
            if is_cmake_name(first, is_cmake_argument_character) {
                for suffix in [
                    "_BINARY_DIR",
                    "_DESCRIPTION",
                    "_HOMEPAGE_URL",
                    "_SOURCE_DIR",
                    "_VERSION",
                    "_VERSION_MAJOR",
                    "_VERSION_MINOR",
                    "_VERSION_PATCH",
                    "_VERSION_TWEAK",
                ] {
                    definitions.variables.insert(format!("{first}{suffix}"));
                }
            }
        }
        "add_library" | "add_executable" => {
            if is_cmake_name(first, is_cmake_argument_character) {
                definitions.targets.insert(first.to_owned());
            }
        }
        "function" | "macro" => {
            if is_cmake_name(first, is_cmake_command_character) {
                definitions.commands.insert(first.to_owned());
            }
            for parameter in arguments.iter().skip(1) {
                if is_cmake_name(parameter, is_cmake_variable_character) {
                    definitions.variables.insert(parameter.clone());
                }
            }
        }
        "find_package" if is_cmake_name(first, is_cmake_command_character) => {
            definitions.variables.insert(format!("{first}_FOUND"));
            definitions.variables.insert(format!("{first}_VERSION"));
        }
        _ => {}
    }
}

fn scan_cmake_expressions(
    source: &str,
    tokens: &[CmakeToken],
    cursor: usize,
) -> CmakeExpressionContext {
    let bytes = source.as_bytes();
    let mut variables = Vec::<CmakeVariableFrame>::new();
    let mut generators = Vec::<usize>::new();
    for token in tokens {
        if token.start >= cursor {
            break;
        }
        if !matches!(token.kind, CmakeTokenKind::Word | CmakeTokenKind::Quoted) {
            continue;
        }
        let end = token.end.min(cursor);
        let mut index = token.start;
        while index < end {
            if bytes[index] == b'\\' {
                index = skip_cmake_escape(bytes, index);
                continue;
            }
            if bytes[index] == b'$' {
                if let Some((next, namespace)) = variable_expression_open(bytes, index, end) {
                    variables.push(CmakeVariableFrame {
                        content_start: next,
                        namespace,
                    });
                    index = next;
                    continue;
                }
                if bytes.get(index + 1) == Some(&b'<') && index + 2 <= end {
                    generators.push(index + 2);
                    index += 2;
                    continue;
                }
            }
            if bytes[index] == b'}' {
                variables.pop();
            } else if bytes[index] == b'>' {
                generators.pop();
            }
            index += 1;
        }
    }
    CmakeExpressionContext {
        variable: variables.last().copied(),
        generator: generators.last().copied(),
    }
}

fn variable_expression_open(
    bytes: &[u8],
    index: usize,
    end: usize,
) -> Option<(usize, CmakeVariableNamespace)> {
    let remaining = bytes.get(index..end)?;
    if remaining.starts_with(b"${") {
        Some((index + 2, CmakeVariableNamespace::Normal))
    } else if remaining.starts_with(b"$ENV{") {
        Some((index + 5, CmakeVariableNamespace::Environment))
    } else if remaining.starts_with(b"$CACHE{") {
        Some((index + 7, CmakeVariableNamespace::Cache))
    } else {
        None
    }
}

fn cmake_tokens(source: &str) -> Vec<CmakeToken> {
    let bytes = source.as_bytes();
    let mut tokens = Vec::new();
    let mut index = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        3
    } else {
        0
    };
    while index < bytes.len() {
        match bytes[index] {
            b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => index += 1,
            b'\\' if cmake_escaped_newline_end(bytes, index).is_some() => {
                index = cmake_escaped_newline_end(bytes, index).unwrap_or(index + 1);
            }
            b'#' => {
                if let Some((equals, content_start)) = cmake_bracket_open(bytes, index + 1) {
                    let close = cmake_bracket_close(bytes, content_start, equals);
                    let end = close.unwrap_or(bytes.len());
                    tokens.push(CmakeToken {
                        kind: CmakeTokenKind::Comment,
                        start: index,
                        end,
                        closed: close.is_some(),
                    });
                    index = end;
                } else {
                    let end = skip_cmake_line_comment(bytes, index + 1);
                    tokens.push(CmakeToken {
                        kind: CmakeTokenKind::Comment,
                        start: index,
                        end,
                        closed: true,
                    });
                    index = end;
                }
            }
            b'[' => {
                if let Some((equals, content_start)) = cmake_bracket_open(bytes, index) {
                    let close = cmake_bracket_close(bytes, content_start, equals);
                    let end = close.unwrap_or(bytes.len());
                    tokens.push(CmakeToken {
                        kind: CmakeTokenKind::Bracket,
                        start: index,
                        end,
                        closed: close.is_some(),
                    });
                    index = end;
                } else {
                    let (end, closed) = lex_cmake_unquoted(bytes, index);
                    tokens.push(CmakeToken {
                        kind: CmakeTokenKind::Word,
                        start: index,
                        end,
                        closed,
                    });
                    index = end;
                }
            }
            b'"' => {
                let (end, closed) = lex_cmake_quoted(bytes, index);
                tokens.push(CmakeToken {
                    kind: CmakeTokenKind::Quoted,
                    start: index,
                    end,
                    closed,
                });
                index = end;
            }
            b'(' => {
                tokens.push(CmakeToken {
                    kind: CmakeTokenKind::LeftParen,
                    start: index,
                    end: index + 1,
                    closed: true,
                });
                index += 1;
            }
            b')' => {
                tokens.push(CmakeToken {
                    kind: CmakeTokenKind::RightParen,
                    start: index,
                    end: index + 1,
                    closed: true,
                });
                index += 1;
            }
            _ => {
                let (end, closed) = lex_cmake_unquoted(bytes, index);
                tokens.push(CmakeToken {
                    kind: CmakeTokenKind::Word,
                    start: index,
                    end,
                    closed,
                });
                index = end;
            }
        }
    }
    tokens
}

fn lex_cmake_quoted(bytes: &[u8], start: usize) -> (usize, bool) {
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index = skip_cmake_escape(bytes, index);
        } else if bytes[index] == b'"' {
            return (index + 1, true);
        } else {
            index += 1;
        }
    }
    (bytes.len(), false)
}

fn lex_cmake_unquoted(bytes: &[u8], start: usize) -> (usize, bool) {
    let mut index = start;
    let mut variable_depth = 0usize;
    let mut generator_depth = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        if variable_depth > 0 {
            if byte == b'\\' {
                index = skip_cmake_escape(bytes, index);
            } else if byte == b'{' {
                variable_depth += 1;
                index += 1;
            } else if byte == b'}' {
                variable_depth -= 1;
                index += 1;
            } else {
                index += 1;
            }
            continue;
        }
        if generator_depth > 0 {
            if byte == b'\\' {
                index = skip_cmake_escape(bytes, index);
            } else if byte == b'$' && bytes.get(index + 1) == Some(&b'<') {
                generator_depth += 1;
                index += 2;
            } else if byte == b'>' {
                generator_depth -= 1;
                index += 1;
            } else {
                index += 1;
            }
            continue;
        }
        match byte {
            b'\\' => index = skip_cmake_escape(bytes, index),
            b'(' | b')' | b'#' => break,
            b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => break,
            b'"' => {
                let (end, closed) = lex_cmake_quoted(bytes, index);
                index = end;
                if !closed {
                    return (index, false);
                }
            }
            b'$' => {
                if let Some((next, _)) = variable_expression_open(bytes, index, bytes.len()) {
                    variable_depth = 1;
                    index = next;
                } else if bytes.get(index + 1) == Some(&b'<') {
                    generator_depth = 1;
                    index += 2;
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    (index, variable_depth == 0 && generator_depth == 0)
}

fn skip_cmake_escape(bytes: &[u8], index: usize) -> usize {
    if let Some(end) = cmake_escaped_newline_end(bytes, index) {
        end
    } else {
        (index + 2).min(bytes.len())
    }
}

fn cmake_escaped_newline_end(bytes: &[u8], index: usize) -> Option<usize> {
    if bytes.get(index) != Some(&b'\\') {
        return None;
    }
    match bytes.get(index + 1) {
        Some(b'\n') => Some(index + 2),
        Some(b'\r') if bytes.get(index + 2) == Some(&b'\n') => Some(index + 3),
        _ => None,
    }
}

fn skip_cmake_line_comment(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index] != b'\n' {
        index += 1;
    }
    index
}

fn cmake_bracket_open(bytes: &[u8], index: usize) -> Option<(usize, usize)> {
    if bytes.get(index) != Some(&b'[') {
        return None;
    }
    let mut cursor = index + 1;
    let mut equals = 0usize;
    while bytes.get(cursor) == Some(&b'=') {
        equals += 1;
        cursor += 1;
    }
    (bytes.get(cursor) == Some(&b'[')).then_some((equals, cursor + 1))
}

fn cmake_bracket_close(bytes: &[u8], mut index: usize, equals: usize) -> Option<usize> {
    while index < bytes.len() {
        if bytes[index] == b']' {
            let mut cursor = index + 1;
            let mut matched = 0usize;
            while matched < equals && bytes.get(cursor) == Some(&b'=') {
                matched += 1;
                cursor += 1;
            }
            if matched == equals && bytes.get(cursor) == Some(&b']') {
                return Some(cursor + 1);
            }
        }
        index += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizer_keeps_comments_brackets_and_nested_variables_opaque() {
        let source = r##"# cmake_minimum_required
#[[ nested ( comment ) ${VALUE} ]]
if(EXISTS $ENV{ProgramFiles(x86)} AND "${CMAKE_CURRENT_SOURCE_DIR}")
  message([[NAPI_MODULE(in_bracket)]] # tail
) # trailing"##;
        let tokens = cmake_tokens(source);
        assert!(
            tokens
                .iter()
                .any(|token| { token.kind == CmakeTokenKind::Comment && token.start == 0 })
        );
        assert!(
            tokens
                .iter()
                .any(|token| { token.kind == CmakeTokenKind::Bracket && token.start > 50 })
        );
        assert_eq!(
            tokens
                .iter()
                .filter(|token| token.kind == CmakeTokenKind::LeftParen)
                .count(),
            2
        );
        assert_eq!(
            tokens
                .iter()
                .filter(|token| token.kind == CmakeTokenKind::RightParen)
                .count(),
            2
        );
    }

    #[test]
    fn completes_commands_and_project_defined_functions_offline() {
        let source = "function(my_helper value)\nendfunction()\ncm";
        let completions = complete_cmake(source, source.len(), false);
        let labels = completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>();
        assert!(labels.contains(&"cmake_minimum_required"));
        assert!(labels.contains(&"cmake_parse_arguments"));
        assert!(completions.iter().all(|item| {
            item.kind == CompletionKind::Command
                && item.replacement_start == source.len() - 2
                && item.replacement_end == source.len()
        }));

        let source = "function(my_helper value)\nendfunction()\nmy_h";
        let completions = complete_cmake(source, source.len(), false);
        assert_eq!(completions[0].label, "my_helper");
        assert_eq!(completions[0].kind, CompletionKind::Command);
        assert_eq!(completions[0].detail, "当前 CMake 文件函数或宏");
    }

    #[test]
    fn explicit_completion_supplies_empty_prefix_but_typing_does_not_flood() {
        assert!(complete_cmake("", 0, false).is_empty());
        let explicit = complete_cmake("", 0, true);
        assert!(explicit.iter().any(|item| item.label == "project"));
        assert!(explicit[0].label < explicit[1].label);
    }

    #[test]
    fn completes_file_variables_and_builtin_variables_in_braced_references() {
        let source = r#"set(MY_FEATURE ON)
option(MY_OPTION "option" ON)
project(Sample)
target_compile_definitions(entry PRIVATE ${MY_"#;
        let cursor = source.len();
        let completions = complete_cmake(source, cursor, false);
        let labels = completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, vec!["MY_FEATURE", "MY_OPTION"]);
        assert!(completions.iter().all(|item| {
            item.kind == CompletionKind::Variable
                && item.replacement_start == cursor - 3
                && item.replacement_end == cursor
                && item.insert_text == item.label
        }));

        let source = "message(\"${CMAKE_CURRENT_";
        let completions = complete_cmake(source, source.len(), false);
        assert!(completions.iter().any(|item| {
            item.label == "CMAKE_CURRENT_SOURCE_DIR" && item.kind == CompletionKind::Variable
        }));
        assert!(
            !completions
                .iter()
                .any(|item| item.label == "CMAKE_MODULE_PATH")
        );

        let source = "project(Sample)\nmessage(${Sample_V";
        let completions = complete_cmake(source, source.len(), false);
        let labels = completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            labels,
            vec![
                "Sample_VERSION",
                "Sample_VERSION_MAJOR",
                "Sample_VERSION_MINOR",
                "Sample_VERSION_PATCH",
                "Sample_VERSION_TWEAK",
            ]
        );
    }

    #[test]
    fn completes_environment_and_generator_expression_namespaces() {
        let Some(environment_name) = env::vars_os()
            .filter_map(|(name, _)| name.into_string().ok())
            .find(|name| !name.is_empty())
        else {
            return;
        };
        let prefix = environment_name.chars().take(2).collect::<String>();
        let source = format!("message($ENV{{{prefix}");
        let completions = complete_cmake(&source, source.len(), false);
        assert!(completions.iter().any(|item| {
            item.label == environment_name
                && item.kind == CompletionKind::Variable
                && item.detail == "环境变量"
        }));

        let source = "target_link_options(entry PRIVATE $<TARGET_";
        let completions = complete_cmake(source, source.len(), false);
        assert!(completions.iter().any(|item| {
            item.label == "TARGET_FILE"
                && item.kind == CompletionKind::Keyword
                && item.replacement_start == source.len() - 7
        }));
    }

    #[test]
    fn completes_conditions_keywords_targets_and_modules_by_context() {
        let source = "if(NOT DEFI";
        let completions = complete_cmake(source, source.len(), false);
        assert_eq!(completions[0].label, "DEFINED");
        assert_eq!(completions[0].kind, CompletionKind::Keyword);

        let source =
            "add_library(native_entry SHARED napi_init.cpp)\ntarget_link_libraries(native_e";
        let completions = complete_cmake(source, source.len(), false);
        assert!(completions.iter().any(|item| {
            item.label == "native_entry"
                && item.kind == CompletionKind::Symbol
                && item.replacement_start == source.len() - "native_e".len()
        }));

        let source = "target_link_libraries(native_entry PUB";
        let completions = complete_cmake(source, source.len(), false);
        let labels = completions
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>();
        assert_eq!(labels, vec!["PUBLIC"]);

        let source = "find_package(Thr";
        let tokens = cmake_tokens(source);
        let state = inspect_cmake_call(source, &tokens, source.len());
        assert_eq!(state.depth, 1, "{state:#?}");
        assert_eq!(state.command.as_deref(), Some("find_package"));
        assert!(
            active_cmake_prefix(source, &tokens, source.len(), is_cmake_argument_character)
                .is_some()
        );
        let completions = complete_cmake(source, source.len(), false);
        assert!(
            completions
                .iter()
                .any(|item| { item.label == "Threads" && item.kind == CompletionKind::ModulePath }),
            "{completions:#?}"
        );
    }

    #[test]
    fn completes_properties_in_property_arguments_and_generator_expressions() {
        let source = "add_library(native_entry SHARED napi_init.cpp)\n\
set_target_properties(native_entry PROPERTIES CXX_ST";
        let completions = complete_cmake(source, source.len(), false);
        let property = completions
            .iter()
            .find(|item| item.label == "CXX_STANDARD")
            .expect("set_target_properties should complete known target properties");
        assert_eq!(property.kind, CompletionKind::Property);
        assert_eq!(property.detail, "CMake 属性");
        assert_eq!(property.replacement_start, source.len() - "CXX_ST".len());

        let source = "set_target_properties(native_entry PROPERTIES CXX_STANDARD 17 LINK_L";
        let completions = complete_cmake(source, source.len(), false);
        assert!(completions.iter().any(|item| {
            item.label == "LINK_LIBRARIES" && item.kind == CompletionKind::Property
        }));

        let source = "get_property(value TARGET native_entry PROPERTY LINK_L";
        let completions = complete_cmake(source, source.len(), false);
        assert!(completions.iter().any(|item| {
            item.label == "LINK_LIBRARIES" && item.kind == CompletionKind::Property
        }));
        assert!(
            !completions
                .iter()
                .any(|item| item.kind == CompletionKind::Symbol)
        );

        let source = "target_compile_definitions(native_entry PRIVATE \
$<TARGET_PROPERTY:native_entry,INTERFACE_INC";
        let completions = complete_cmake(source, source.len(), false);
        let property = completions
            .iter()
            .find(|item| item.label == "INTERFACE_INCLUDE_DIRECTORIES")
            .expect("TARGET_PROPERTY should complete target properties");
        assert_eq!(property.kind, CompletionKind::Property);
        assert_eq!(property.detail, "CMake 目标属性");
        assert_eq!(
            property.replacement_start,
            source.len() - "INTERFACE_INC".len()
        );

        let source = "target_link_options(entry PRIVATE \
$<TARGET_PROPERTY:$<TARGET_NAME_IF_EXISTS:entry>,INTERFACE_INC";
        let completions = complete_cmake(source, source.len(), false);
        assert!(completions.iter().any(|item| {
            item.label == "INTERFACE_INCLUDE_DIRECTORIES" && item.kind == CompletionKind::Property
        }));

        let source = "target_link_options(entry PRIVATE $<TARGET_";
        let completions = complete_cmake(source, source.len(), false);
        assert!(
            completions.iter().any(|item| {
                item.label == "TARGET_FILE" && item.kind == CompletionKind::Keyword
            })
        );
        assert!(
            !completions
                .iter()
                .any(|item| item.kind == CompletionKind::Property)
        );
    }

    #[test]
    fn limits_target_suggestions_to_target_arguments_and_preserves_scope_keywords() {
        let source = "add_library(native_entry SHARED napi_init.cpp)\n\
set_property(TARGET native_";
        let completions = complete_cmake(source, source.len(), false);
        assert!(
            completions.iter().any(|item| {
                item.label == "native_entry" && item.kind == CompletionKind::Symbol
            })
        );

        let source = "add_library(native_entry SHARED napi_init.cpp)\n\
target_link_libraries(native_entry PRIV";
        let completions = complete_cmake(source, source.len(), false);
        assert!(
            completions
                .iter()
                .any(|item| { item.label == "PRIVATE" && item.kind == CompletionKind::Keyword })
        );
        assert!(
            !completions
                .iter()
                .any(|item| item.kind == CompletionKind::Symbol)
        );

        let source = "set_target_properties(native_entry PROP";
        let completions = complete_cmake(source, source.len(), false);
        assert!(
            completions
                .iter()
                .any(|item| { item.label == "PROPERTIES" && item.kind == CompletionKind::Keyword })
        );

        let source = "get_property(value TARGET TAR";
        let completions = complete_cmake(source, source.len(), false);
        assert!(
            completions
                .iter()
                .any(|item| { item.label == "TARGET" && item.kind == CompletionKind::Keyword })
        );
    }

    #[test]
    fn completes_bare_variable_positions_and_skips_opaque_contexts() {
        let source = "set(MY_LIST one)\nlist(APPEND MY_L";
        let completions = complete_cmake(source, source.len(), false);
        assert!(
            completions
                .iter()
                .any(|item| { item.label == "MY_LIST" && item.kind == CompletionKind::Variable })
        );

        let comment = "# cmake_minimum";
        assert!(complete_cmake(comment, comment.len(), true).is_empty());
        let bracket = "message([[${CMAKE_CURRENT";
        assert!(complete_cmake(bracket, bracket.len(), true).is_empty());
        let quoted = "message(\"plain text\"";
        assert!(complete_cmake(quoted, quoted.len(), true).is_empty());
    }

    #[test]
    fn closes_call_context_after_nested_parentheses_and_ignores_stale_variables() {
        let source = "if(EXISTS $ENV{ProgramFiles(x86)})\nset(TEMP on)\nunset(TEMP)\ncm";
        let completions = complete_cmake(source, source.len(), false);
        assert!(
            completions
                .iter()
                .all(|item| item.kind == CompletionKind::Command)
        );
        assert!(completions.iter().any(|item| item.label == "cmake_policy"));

        let source = "set(TEMP on)\nunset(TEMP)\nmessage(${TE";
        let completions = complete_cmake(source, source.len(), false);
        assert!(!completions.iter().any(|item| item.label == "TEMP"));
    }

    #[test]
    fn completes_workspace_files_and_directories_only_in_path_contexts() {
        let files = vec![
            CmakeFileCandidate {
                path: "../project.json".into(),
                is_directory: false,
            },
            CmakeFileCandidate {
                path: "../shared".into(),
                is_directory: true,
            },
            CmakeFileCandidate {
                path: "include".into(),
                is_directory: true,
            },
            CmakeFileCandidate {
                path: "include/napi.h".into(),
                is_directory: false,
            },
            CmakeFileCandidate {
                path: "my sources/main file.cpp".into(),
                is_directory: false,
            },
            CmakeFileCandidate {
                path: "napi_init.cpp".into(),
                is_directory: false,
            },
            CmakeFileCandidate {
                path: "src/helper.cmake".into(),
                is_directory: false,
            },
        ];
        let complete = |source: &str, explicit: bool| {
            complete_cmake_with_files(source, source.len(), explicit, &files)
        };

        let source = "add_library(native_entry SHARED napi_";
        let completions = complete(source, false);
        assert!(
            completions
                .iter()
                .any(|item| { item.label == "napi_init.cpp" && item.kind == CompletionKind::Path })
        );

        let source = "target_sources(native_entry PRIVATE ";
        let completions = complete(source, true);
        let paths = completions
            .iter()
            .filter(|item| item.kind == CompletionKind::Path)
            .collect::<Vec<_>>();
        let directory = paths
            .iter()
            .position(|item| item.label == "include/")
            .expect("directories should be completed");
        let file = paths
            .iter()
            .position(|item| item.label == "napi_init.cpp")
            .expect("files should be completed");
        assert!(directory < file, "directories should sort before files");

        let source = "target_include_directories(native_entry PRIVATE inc";
        let completions = complete(source, false);
        assert_eq!(
            completions
                .iter()
                .filter(|item| item.kind == CompletionKind::Path)
                .map(|item| item.label.as_str())
                .collect::<Vec<_>>(),
            vec!["include/"]
        );

        let source = "add_library(native_entry \"my sources/main";
        let completions = complete(source, false);
        let file = completions
            .iter()
            .find(|item| item.label == "my sources/main file.cpp")
            .expect("quoted paths with spaces should be completed");
        assert_eq!(file.replacement_start, source.find("my sources").unwrap());
        assert_eq!(file.replacement_end, source.len());

        let source = "add_custom_command(OUTPUT ../proj";
        let completions = complete(source, false);
        assert!(
            completions.iter().any(|item| {
                item.label == "../project.json" && item.kind == CompletionKind::Path
            })
        );

        let source = "include(src/";
        let completions = complete(source, false);
        assert!(
            completions.iter().any(|item| {
                item.label == "src/helper.cmake" && item.kind == CompletionKind::Path
            })
        );

        let source = "set(SOURCES napi_";
        let completions = complete(source, false);
        assert!(
            !completions
                .iter()
                .any(|item| item.kind == CompletionKind::Path)
        );

        let source = "add_library(native_entry \"SH";
        assert!(complete(source, true).is_empty());
        let source = "message(\"plain text\"";
        assert!(complete(source, true).is_empty());
    }
}
