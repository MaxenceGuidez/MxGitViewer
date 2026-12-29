use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels,
    SharedString, Style, TransformationMatrix, Window, px, rgb, size,
};
use mx_git_viewer::images;
use rustc_hash::{FxHashMap, FxHashSet};
use std::panic::Location;
use std::sync::LazyLock;

const SIZE: Pixels = px(16.);

const WHITE: u32 = 0xffffff;
const DARK: u32 = 0x26282c;
const GREY: u32 = 0x9aa0a8;
const LIGHT: u32 = 0xd1d3d9;
const BLUE: u32 = 0x5a9cf8;
const NAVY: u32 = 0x3b76d6;
const SKY: u32 = 0x4fc3e8;
const TEAL: u32 = 0x3fb8a8;
const GREEN: u32 = 0x73bd79;
const FOREST: u32 = 0x3f9a56;
const LIME: u32 = 0xa9c95c;
const YELLOW: u32 = 0xf0c850;
const GOLD: u32 = 0xc9a75a;
const ORANGE: u32 = 0xe88a4a;
const RUST: u32 = 0xd9794a;
const RED: u32 = 0xe5645f;
const CRIMSON: u32 = 0xc9444a;
const PINK: u32 = 0xe57ab0;
const PURPLE: u32 = 0xb086e8;
const VIOLET: u32 = 0x8558d8;

/// A drawing of a single color: the graphics card only keeps its shape.
#[derive(Clone, Copy)]
struct Layer {
    path: &'static str,
    content: &'static [u8],
    color: u32,
}

/// Layers over each other, the first one at the back.
type Icon = &'static [Layer];

/// Drawings of `assets/icons/files`, each one with its color.
macro_rules! icon {
    ($($name:literal $color:expr),+) => {
        &[$(Layer {
            path: concat!("icons/files/", $name, ".svg"),
            content: include_bytes!(concat!("../../assets/icons/files/", $name, ".svg")),
            color: $color,
        }),+]
    };
}

const PLAIN: Icon = icon!("file" GREY);
const PICTURE: Icon = icon!("image" GREEN);

/// Names of files, in lower case. They stand for the ones that add something to them too: ".env" for ".env.local",
/// "vite.config" for "vite.config.ts", "readme" for "README.md" and "dockerfile" for "Dockerfile.dev".
const NAMES: &[(Icon, &[&str])] = &[
    // Git and its hosts
    (icon!("git" RUST), &[
        ".gitignore", ".gitattributes", ".gitmodules", ".gitconfig", ".gitkeep", ".keep", ".mailmap", ".gitmessage",
        ".git-blame-ignore-revs", ".lfsconfig", "codeowners", ".gitreview",
    ]),
    (icon!("gitlab" ORANGE), &[".gitlab-ci.yml", ".gitlab-ci.yaml"]),
    (icon!("pipeline" BLUE), &[
        "jenkinsfile", ".travis.yml", "azure-pipelines.yml", "azure-pipelines.yaml", "appveyor.yml", ".appveyor.yml",
        "bitbucket-pipelines.yml", "cloudbuild.yaml", "cloudbuild.yml", ".drone.yml", ".woodpecker.yml",
        "buildspec.yml",
        "action.yml", "action.yaml", "dependabot.yml", "renovate.json", ".renovaterc", "codecov.yml", ".codecov.yml",
        ".pre-commit-config.yaml", "lefthook.yml", ".releaserc", "release.config", "procfile", "netlify.toml",
        "vercel.json", "now.json", "fly.toml", "render.yaml", "railway.json", "firebase.json", ".firebaserc",
        "wrangler.toml", "wrangler.jsonc", "wrangler.json",
    ]),
    // documents
    (icon!("readme" BLUE), &["readme", "read_me", "readme-first"]),
    (icon!("license" GOLD), &[
        "license", "licence", "copying", "copying.lesser", "unlicense", "notice", "copyright", "patents", "eula",
        "license-mit", "license-apache", "third_party_licenses", "third-party-notices", "thirdpartynotices",
    ]),
    (icon!("changelog" GREEN), &["changelog", "changes", "history", "news", "releases", "release_notes", "whatsnew"]),
    (icon!("contact" SKY), &[
        "authors", "contributors", "maintainers", "contributing", "code_of_conduct", "governance", "support", "owners",
        "humans.txt",
    ]),
    (icon!("lock" GREEN), &["security", "security.txt"]),
    (icon!("text" GREEN), &["todo", "roadmap", "install"]),
    (icon!("robot" GREY), &["robots.txt"]),
    (icon!("sparkle" ORANGE), &[
        "claude", "agents", "gemini", "copilot-instructions", ".cursorrules", ".cursorignore", ".windsurfrules",
        ".clinerules", ".aiignore", ".claudeignore", "llms.txt", "llms-full.txt", ".mcp.json", "mcp.json", "skill",
    ]),
    // containers and servers
    (icon!("docker" SKY), &[
        "dockerfile", "containerfile", ".dockerignore", "docker-compose.yml", "docker-compose.yaml", "compose.yml",
        "compose.yaml", "docker-compose.override.yml", "docker-compose.dev.yml", "docker-compose.prod.yml",
        "docker-compose.test.yml", "docker-bake.hcl", "devcontainer.json", ".containerignore",
    ]),
    (icon!("kubernetes" BLUE), &[
        "kustomization.yaml", "kustomization.yml", "chart.yaml", ".helmignore", "helmfile.yaml", "skaffold.yaml",
    ]),
    (icon!("terraform" PURPLE), &[".terraform.lock.hcl", ".terraformrc", "terraform.rc"]),
    (icon!("globe" GREEN), &[
        "nginx.conf", "httpd.conf", "apache2.conf", ".htaccess", ".htpasswd", "caddyfile", "web.config", "cname",
        "_redirects", "_headers", "hosts",
    ]),
    // build tools
    (icon!("hammer" GREY), &[
        "makefile", "gnumakefile", "justfile", "taskfile.yml", "taskfile.yaml", "rakefile", "sconstruct", "sconscript",
        "meson.build", "meson_options.txt", "meson.options", "build.ninja", "configure", "configure.ac", "build.xml",
        "vagrantfile", "brewfile", "fastfile", "appfile", "dangerfile", "guardfile", "capfile", "earthfile", "tiltfile",
        "xmake.lua", "premake5.lua", "build.zig", "build.rs", "build.sbt", "buildfile", "makefile.am", "makefile.in",
    ]),
    (icon!("cmake-left" BLUE, "cmake-right" RED, "cmake-base" GREEN), &[
        "cmakelists.txt", "cmakecache.txt", "cmakepresets.json", "cmakeuserpresets.json",
    ]),
    (icon!("tile" FOREST, "letters-bzl" WHITE), &[
        "build.bazel", "workspace.bazel", "module.bazel", ".bazelrc", ".bazelversion", "workspace",
    ]),
    (icon!("tile" TEAL, "letters-g" WHITE), &[
        "build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts", "gradle.properties", "gradlew",
        "gradlew.bat", "gradle-wrapper.properties", "init.gradle", "libs.versions.toml",
    ]),
    (icon!("feather" RED), &["pom.xml", "mvnw", "mvnw.cmd", "maven-wrapper.properties"]),
    // packages
    (icon!("crate" RUST), &["cargo.toml"]),
    (icon!("lock" RUST), &["cargo.lock"]),
    (icon!("rust" RUST), &[
        "rust-toolchain", "rustfmt.toml", ".rustfmt.toml", "clippy.toml", ".clippy.toml", "deny.toml",
    ]),
    (icon!("npm" CRIMSON, "npm-letter" WHITE), &["package.json", ".npmrc", ".npmignore", "npm-shrinkwrap.json"]),
    (icon!("lock" RED), &["package-lock.json"]),
    (icon!("lock" SKY), &["yarn.lock"]),
    (icon!("lock" ORANGE), &["pnpm-lock.yaml"]),
    (icon!("lock" PINK), &["bun.lock", "bun.lockb"]),
    (icon!("lock" LIGHT), &["deno.lock"]),
    (icon!("box" SKY), &[".yarnrc", ".yarnrc.yml", ".yarn-integrity", ".pnp.cjs", ".pnp.loader.mjs"]),
    (icon!("box" ORANGE), &["pnpm-workspace.yaml", ".pnpmfile.cjs", ".pnpm-workspace-state.json"]),
    (icon!("box" PINK), &["bunfig.toml"]),
    (icon!("box" LIGHT), &["deno.json", "deno.jsonc", "import_map.json"]),
    (icon!("box" GOLD), &[
        "composer.json", "bower.json", "conanfile.txt", "conanfile.py", "vcpkg.json", "vcpkg-configuration.json",
    ]),
    (icon!("lock" GOLD), &["composer.lock", "vcpkg-lock.json"]),
    (icon!("box" BLUE), &[
        "requirements.txt", "requirements-dev.txt", "requirements.in", "constraints.txt", "pyproject.toml", "setup.py",
        "setup.cfg", "pipfile", "manifest.in", "environment.yml", "environment.yaml", "nuget.config", "packages.config",
        "directory.packages.props", "pubspec.yaml", "paket.dependencies", "package.swift", "podfile", "cartfile",
    ]),
    (icon!("lock" BLUE), &[
        "pipfile.lock", "poetry.lock", "uv.lock", "pdm.lock", "pixi.lock", "packages.lock.json", "pubspec.lock",
        "package.resolved", "podfile.lock", "cartfile.resolved", "paket.lock",
    ]),
    (icon!("python-top" BLUE, "python-bottom" YELLOW), &[
        ".python-version", "tox.ini", "pytest.ini", ".pylintrc", "pylintrc", ".flake8", "mypy.ini", ".mypy.ini",
        "ruff.toml", ".ruff.toml", ".coveragerc", "pyrightconfig.json", ".isort.cfg",
    ]),
    (icon!("box" RED), &["gemfile", ".gemrc"]),
    (icon!("lock" RED), &["gemfile.lock"]),
    (icon!("ruby" RED), &[".ruby-version", ".rspec", ".rubocop.yml", "config.ru", ".irbrc"]),
    (icon!("box" SKY), &["go.mod", "go.work"]),
    (icon!("lock" SKY), &["go.sum", "go.work.sum"]),
    (icon!("lock" PURPLE), &["mix.lock", "flake.lock"]),
    (icon!("elixir" PURPLE), &["mix.exs", ".formatter.exs"]),
    // tools of the web
    (icon!("tile" BLUE, "letters-ts" WHITE), &[
        "tsconfig.json", "tsconfig.app.json", "tsconfig.node.json", "tsconfig.base.json", "tsconfig.build.json",
        "tsconfig.lib.json", "tsconfig.spec.json", "tsconfig.test.json", "tsconfig.eslint.json", "tslint.json",
        "typedoc.json", "tsup.config",
    ]),
    (icon!("tile" YELLOW, "letters-js" DARK), &["jsconfig.json", ".jshintrc", ".jshintignore"]),
    (icon!("bolt" PURPLE), &["vite.config", "electron.vite.config", "vite-env.d.ts"]),
    (icon!("flask" LIME), &["vitest.config", "vitest.workspace", "vitest.setup"]),
    (icon!("flask" RED), &[
        "jest.config", "jest.setup", "jest.preset", "karma.conf.js", ".mocharc", "protractor.conf.js",
    ]),
    (icon!("flask" GREEN), &["playwright.config", "cypress.config", "cypress.json", "wdio.conf.ts", "wdio.conf.js"]),
    (icon!("hexagons" VIOLET), &[
        ".eslintrc", ".eslintignore", "eslint.config", ".oxlintrc.json", ".stylelintrc", ".stylelintignore",
        "stylelint.config",
    ]),
    (icon!("formatted" PINK), &[
        ".prettierrc", ".prettierignore", "prettier.config", "biome.json", "biome.jsonc", "dprint.json",
    ]),
    (icon!("waves" SKY), &["tailwind.config", "tailwind.css", "windi.config", "uno.config"]),
    (icon!("cube" SKY), &[
        "webpack.config", "webpack.common.js", "webpack.dev.js", "webpack.prod.js", "webpack.mix.js", "rspack.config",
        "rsbuild.config",
    ]),
    (icon!("box" RED), &["rollup.config", "rolldown.config"]),
    (icon!("tile" YELLOW, "letters-b" DARK), &[".babelrc", "babel.config", ".swcrc"]),
    (icon!("palette" RED), &["postcss.config", ".postcssrc", ".browserslistrc", "browserslist"]),
    (icon!("tile" LIGHT, "letters-n" DARK), &["next.config", "next-env.d.ts"]),
    (icon!("mountains" GREEN), &["nuxt.config", ".nuxtrc", ".nuxtignore"]),
    (icon!("svelte" RUST), &["svelte.config"]),
    (icon!("astro" ORANGE), &["astro.config"]),
    (icon!("vue-outer" GREEN, "vue-inner" 0x42597a), &["vue.config", "quasar.config"]),
    (icon!("angular-shield" CRIMSON, "angular" WHITE), &["angular.json", ".angular-cli.json", "ng-package.json"]),
    (icon!("atom" SKY), &[
        "react-router.config", "remix.config", "gatsby-config.js", "gatsby-node.js", "metro.config",
        "react-native.config",
    ]),
    (icon!("hexagon" GREEN, "letters-n" DARK), &[".node-version", ".nvmrc", "nodemon.json", ".noderc"]),
    (icon!("pipeline" RED), &[
        "nx.json", "turbo.json", "lerna.json", "gulpfile", "gruntfile", "project.json", "workspace.json", "rush.json",
    ]),
    (icon!("prisma" TEAL), &["prisma.config", "schema.prisma"]),
    (icon!("diagram" LIME), &["drizzle.config"]),
    (icon!("graphql" PINK), &[".graphqlrc", "graphql.config", "codegen.yml", "codegen.ts"]),
    (icon!("globe" BLUE), &["manifest.webmanifest", "site.webmanifest", "browserconfig.xml", "sitemap.xml"]),
    // settings
    (icon!("tile" YELLOW, "letters-env" DARK), &[".env", ".envrc", ".flaskenv", ".dev.vars"]),
    (icon!("mouse" LIGHT), &[".editorconfig"]),
    (icon!("sliders" GREY), &[
        ".clang-format", ".clang-tidy", ".clangd", ".watchmanconfig", ".ignore", ".rgignore", ".npmpackagejsonlintrc",
        "config", ".tool-versions", "mise.toml", ".mise.toml", ".wslconfig", "global.json", "directory.build.props",
        "directory.build.targets", "doxyfile", ".inputrc", ".vimrc", ".gvimrc", ".ideavimrc",
        "desktop.ini",
    ]),
    (icon!("terminal" GREEN), &[
        ".bashrc", ".bash_profile", ".bash_aliases", ".bash_logout", ".profile", ".zshrc", ".zshenv", ".zprofile",
        ".zlogin", ".cshrc", ".kshrc", "pkgbuild", "apkbuild", "crontab",
    ]),
    (icon!("key" GOLD), &[
        "id_rsa", "id_ed25519", "id_ecdsa", "id_dsa", "authorized_keys", "known_hosts", ".netrc", ".pgpass",
    ]),
    (icon!("backup" GREY), &[".bash_history", ".zsh_history", ".python_history", ".node_repl_history"]),
    (icon!("snowflake" SKY), &["flake.nix", "shell.nix", "default.nix"]),
    // projects of applications
    (icon!("godot" 0x478cbf, "godot-eyes" WHITE), &["project.godot", "export_presets.cfg"]),
    (icon!("unity" LIGHT), &["projectversion.txt", "projectsettings.asset"]),
    (icon!("android" GREEN), &["androidmanifest.xml", "proguard-rules.pro", "local.properties"]),
    (icon!("apple" GREY), &["info.plist", ".ds_store"]),
    (icon!("program" SKY), &[
        "app.manifest", "package.appxmanifest", "tauri.conf.json", "electron-builder.yml", "electron-builder.json",
    ]),
];

/// Extensions, in lower case, the longest ones first: "d.ts" goes before "ts".
const EXTENSIONS: &[(Icon, &[&str])] = &[
    // JavaScript and the web
    (icon!("tile" BLUE, "letters-ts" WHITE), &["ts", "mts", "cts"]),
    (icon!("tile-outline" BLUE, "letters-ts" BLUE), &["d.ts", "d.mts", "d.cts"]),
    (icon!("tile" YELLOW, "letters-js" DARK), &["js", "mjs", "cjs", "es6", "jsm"]),
    (icon!("flask" BLUE), &[
        "spec.ts", "test.ts", "spec.tsx", "test.tsx", "e2e.ts", "e2e-spec.ts", "cy.ts", "spec.mts", "test.mts",
        "test-d.ts",
    ]),
    (icon!("flask" YELLOW), &[
        "spec.js", "test.js", "spec.jsx", "test.jsx", "e2e.js", "cy.js", "spec.mjs", "test.mjs", "spec.cjs", "test.cjs",
    ]),
    (icon!("flask" GREEN), &["spec.vue", "test.py", "spec.rb", "test.php", "test.cs", "feature", "snap"]),
    (icon!("gear" BLUE), &["config.ts", "config.mts", "config.cts"]),
    (icon!("gear" YELLOW), &["config.js", "config.mjs", "config.cjs"]),
    (icon!("storybook" PINK), &[
        "stories.ts", "stories.tsx", "stories.js", "stories.jsx", "stories.mdx", "stories.svelte", "stories.vue",
    ]),
    (icon!("angular-shield" CRIMSON, "angular" WHITE), &["component.ts", "directive.ts", "pipe.ts", "ng.html"]),
    (icon!("atom" SKY), &["tsx", "jsx"]),
    (icon!("vue-outer" GREEN, "vue-inner" 0x42597a), &["vue"]),
    (icon!("svelte" RUST), &["svelte", "svelte.ts", "svelte.js"]),
    (icon!("astro" ORANGE), &["astro"]),
    (icon!("shield" RUST, "html" WHITE), &["html", "htm", "xhtml", "shtml", "mhtml", "mht"]),
    (icon!("shield" NAVY, "css" WHITE), &["css", "pcss", "postcss"]),
    (icon!("sass" PINK), &["scss", "sass"]),
    (icon!("less" BLUE), &["less"]),
    (icon!("palette" LIME), &["styl", "stylus"]),
    (icon!("template" RED), &["blade.php"]),
    (icon!("template" ORANGE), &[
        "hbs", "handlebars", "mustache", "ejs", "erb", "html.erb", "haml", "slim", "liquid", "njk", "jinja", "jinja2",
        "j2", "tmpl", "tpl", "gotmpl", "ftl", "ftlh", "vm", "eta", "heex", "eex", "leex", "tt", "t4",
    ]),
    (icon!("template" LIME), &["twig", "html.twig", "latte", "phtml"]),
    (icon!("template" VIOLET), &["cshtml", "vbhtml", "razor", "aspx", "ascx", "asax", "ashx", "master"]),
    (icon!("template" SKY), &["jsp", "jspx", "jsf", "templ"]),
    (icon!("tile" 0xa86454, "letters-pug" WHITE), &["pug", "jade"]),
    (icon!("wasm" VIOLET, "wasm-letters" WHITE), &["wasm", "wat", "wast"]),
    (icon!("graphql" PINK), &["graphql", "gql", "graphqls"]),
    (icon!("prisma" TEAL), &["prisma"]),
    (icon!("source-map" GREY), &["map", "js.map", "css.map"]),
    (icon!("globe" BLUE), &["webmanifest", "har", "rss", "atom", "http", "rest", "wsdl", "crx", "xpi"]),
    // languages
    (icon!("rust" RUST), &["rs", "ron"]),
    (icon!("python-top" BLUE, "python-bottom" YELLOW), &["py", "pyw", "pyi", "pyx", "pxd", "pyc", "pyo", "pyz", "whl"]),
    (icon!("tile" 0x39a9c9, "letters-go" WHITE), &["go"]),
    (icon!("java" ORANGE), &["java", "jav", "jsh"]),
    (icon!("java" GREY), &["class", "jar", "war", "ear", "jmod"]),
    (icon!("kotlin-left" BLUE, "kotlin-right" PURPLE), &["kt", "kts", "ktm"]),
    (icon!("scala" RED), &["scala", "sc", "sbt"]),
    (icon!("tile" 0x5f93b5, "letters-gr" WHITE), &["groovy", "gvy"]),
    (icon!("tile" TEAL, "letters-g" WHITE), &["gradle", "gradle.kts"]),
    (icon!("clojure" GREEN), &["clj", "cljs", "cljc", "edn"]),
    (icon!("hexagon" NAVY, "letters-c" WHITE), &["c"]),
    (icon!("hexagon" NAVY, "letters-cpp" WHITE), &["cpp", "cc", "cxx", "c++", "ipp", "tpp", "inl", "ixx", "cppm"]),
    (icon!("hexagon" VIOLET, "letters-csharp" WHITE), &["cs", "csx", "cake"]),
    (icon!("tile" VIOLET, "letters-h" WHITE), &["h"]),
    (icon!("tile" VIOLET, "letters-h-plus" WHITE), &["hpp", "hh", "hxx", "h++"]),
    (icon!("tile" 0x378bba, "letters-f-sharp" WHITE), &["fs", "fsi", "fsx", "fsscript"]),
    (icon!("tile" 0x4a7fc4, "letters-vb" WHITE), &["vb", "vbs", "bas", "vba", "frm"]),
    (icon!("tile" NAVY, "letters-m" WHITE), &["m"]),
    (icon!("tile" NAVY, "letters-mm" WHITE), &["mm"]),
    (icon!("php" 0x7a80c0, "php-letters" WHITE), &["php", "php3", "php4", "php5", "php8", "phps", "phpt"]),
    (icon!("box" 0x7a80c0), &["phar"]),
    (icon!("ruby" RED), &["rb", "rbw", "rake", "gemspec", "ru", "rbs", "rbi"]),
    (icon!("swift" ORANGE), &["swift"]),
    (icon!("dart" SKY), &["dart"]),
    (icon!("lua" BLUE), &["lua", "luau", "rockspec", "moon"]),
    (icon!("haskell" PURPLE), &["hs", "lhs", "hsc", "cabal"]),
    (icon!("lambda" SKY), &["purs", "dhall", "agda", "idr", "lean", "elm", "gleam", "fut"]),
    (icon!("lisp" LIGHT), &["lisp", "lsp", "cl", "el", "elc", "asd"]),
    (icon!("parens" RED), &["scm", "ss", "rkt", "sld", "fnl", "janet", "hy"]),
    (icon!("elixir" PURPLE), &["ex", "exs"]),
    (icon!("tile" CRIMSON, "letters-er" WHITE), &["erl", "hrl", "escript", "app.src"]),
    (icon!("julia-top" GREEN, "julia-left" RED, "julia-right" PURPLE), &["jl"]),
    (icon!("tile" 0x4a6fb0, "letters-pl" WHITE), &["pl", "pm", "pod", "raku", "rakumod", "p6", "perl"]),
    (icon!("tile" 0x3f74c4, "letters-r" WHITE), &["r", "rdata", "rds", "rproj"]),
    (icon!("matlab" ORANGE), &["mlx", "mlapp", "slx", "fig", "mex", "mltbx"]),
    (icon!("sigma" SKY), &["nb", "wl", "wls", "sage", "mw", "mpl", "oct"]),
    (icon!("crystal" LIGHT), &["cr"]),
    (icon!("nim" YELLOW), &["nim", "nims", "nimble"]),
    (icon!("zig" ORANGE), &["zig", "zon"]),
    (icon!("tile" CRIMSON, "letters-d" WHITE), &["d", "di"]),
    (icon!("tile" 0x5d87bf, "letters-v" WHITE), &["v", "vv"]),
    (icon!("tile" ORANGE, "letters-ml" WHITE), &["ml", "mli", "mll", "mly", "sml", "re", "rei", "resi"]),
    (icon!("tile" ORANGE, "letters-hx" WHITE), &["hx", "hxml", "hxproj"]),
    (icon!("tile" CRIMSON, "letters-as" WHITE), &["as", "swf", "fla"]),
    (icon!("tile" CRIMSON, "letters-pas" WHITE), &["pas", "pp", "dpr", "dfm", "lpr", "lfm", "dpk"]),
    (icon!("tile" VIOLET, "letters-f" WHITE), &["f", "for", "f77", "f90", "f95", "f03", "f08", "ftn"]),
    (icon!("tile" 0x3f8f6b, "letters-ada" WHITE), &["ada", "adb", "ads"]),
    (icon!("tile" 0x3a6ea5, "letters-co" WHITE), &["cob", "cbl", "cpy", "cobol"]),
    (icon!("tile" 0x6a8a4a, "letters-tcl" WHITE), &["tcl", "tk"]),
    (icon!("tile" FOREST, "letters-ahk" WHITE), &["ahk", "ah2"]),
    (icon!("tile" NAVY, "letters-au" WHITE), &["au3"]),
    (icon!("tile" 0x3f8fd0, "letters-al" WHITE), &["al"]),
    (icon!("tile" 0x4a78b8, "letters-sas" WHITE), &["sas", "sas7bdat"]),
    (icon!("chip" GREY), &[
        "asm", "s", "nasm", "masm", "a51", "ll", "bc", "hex", "ihex", "uf2", "elf", "ino", "pde", "vhd", "vhdl", "sv",
        "svh", "vh", "xdc", "sdc", "bit", "kicad_pcb", "kicad_sch", "kicad_pro", "brd", "sch", "gbr", "dts", "dtsi",
    ]),
    (icon!("ethereum" PURPLE), &["sol", "vy", "cairo", "move"]),
    (icon!("snowflake" SKY), &["nix", "drv"]),
    (icon!("bolt" YELLOW), &["coffee", "litcoffee", "cson", "ls", "mojo"]),
    // data and settings
    (icon!("braces" GOLD), &[
        "json", "jsonc", "json5", "jsonl", "ndjson", "geojson", "topojson", "jsonld", "webapp", "avsc", "bson",
    ]),
    (icon!("yaml" RED), &["yaml", "yml"]),
    (icon!("toml" ORANGE), &["toml"]),
    (icon!("xml" ORANGE), &[
        "xml", "xsd", "xsl", "xslt", "dtd", "xaml", "axaml", "plist", "resx", "resw", "rng", "xul", "fxml", "xib",
        "storyboard", "nuspec",
    ]),
    (icon!("sliders" GREY), &[
        "ini", "cfg", "conf", "config", "cnf", "properties", "prefs", "rc", "inf", "props", "targets", "cmake.in",
        "desktop", "service", "opt", "settings", "editorconfig", "reds", "theme",
    ]),
    (icon!("tile" YELLOW, "letters-env" DARK), &["env"]),
    (icon!("lock" GREY), &["lock", "lck"]),
    (icon!("schema" TEAL), &[
        "proto", "thrift", "capnp", "fbs", "avdl", "asn1", "idl", "openapi.json", "openapi.yaml", "openapi.yml",
        "swagger.json", "swagger.yaml", "schema.json", "smithy", "raml", "tsp",
    ]),
    (icon!("table" GREEN), &["csv", "tsv", "psv", "ssv"]),
    (icon!("query" GOLD), &[
        "sql", "psql", "pgsql", "mysql", "plsql", "tsql", "pls", "pkb", "pks", "cql", "cypher", "hql", "prql", "kql",
        "sparql", "rq",
    ]),
    (icon!("database" GOLD), &[
        "db", "db3", "sqlite", "sqlite3", "s3db", "mdb", "accdb", "mdf", "ldf", "ndf", "dbf", "sdf", "realm", "rdb",
        "dump", "duckdb", "db-wal", "db-shm", "fdb", "gdb", "ibd",
    ]),
    (icon!("data" TEAL), &[
        "dat", "data", "parquet", "arrow", "feather", "orc", "avro", "h5", "hdf5", "hdf", "nc", "npy", "npz", "pkl",
        "pickle", "msgpack", "cbor", "protobuf", "pb", "rec", "tfrecord",
    ]),
    (icon!("sparkle" PURPLE), &[
        "onnx", "pt", "pth", "ckpt", "safetensors", "gguf", "ggml", "tflite", "mlmodel", "keras", "joblib", "prompt",
    ]),
    (icon!("chart" GREEN), &[
        "plt", "gnuplot", "gp", "vega", "vl", "pbix", "pbit", "twb", "twbx", "qvw", "prof", "trace", "etl", "perf",
    ]),
    (icon!("translation" BLUE), &[
        "po", "pot", "mo", "xliff", "xlf", "arb", "strings", "stringsdict", "xcstrings", "lang", "tmx", "qm", "lproj",
    ]),
    (icon!("globe" GREEN), &["kml", "kmz", "gpx", "shp", "shx", "prj", "osm", "pbf", "mbtiles", "gpkg", "las", "laz"]),
    (icon!("log" GREY), &["log", "out", "err", "trc", "stacktrace"]),
    (icon!("pipeline" BLUE), &["jenkinsfile"]),
    // scripts and servers
    (icon!("terminal" GREEN), &[
        "sh", "bash", "zsh", "fish", "ksh", "csh", "tcsh", "nu", "command", "awk", "sed", "exp", "bats", "ebuild",
        "elv", "xsh",
    ]),
    (icon!("powershell" BLUE), &["ps1", "psm1", "psd1", "ps1xml", "pssc", "psrc", "cdxml"]),
    (icon!("batch" LIGHT), &["bat", "cmd", "btm", "wsf", "wsh"]),
    (icon!("docker" SKY), &["dockerfile", "containerfile", "dockerignore"]),
    (icon!("terraform" PURPLE), &[
        "tf", "tfvars", "tfstate", "tf.json", "tofu", "hcl", "nomad", "tfstate.backup", "pkr.hcl",
    ]),
    (icon!("schema" SKY), &["bicep", "bicepparam", "pulumi", "cue", "jsonnet", "libsonnet", "rego", "sentinel"]),
    (icon!("hammer" GREY), &[
        "mk", "mak", "make", "ninja", "am", "ac", "m4", "just", "bp", "gyp", "gypi", "gn", "pri", "pro", "qbs",
    ]),
    (icon!("cmake-left" BLUE, "cmake-right" RED, "cmake-base" GREEN), &["cmake"]),
    (icon!("tile" FOREST, "letters-bzl" WHITE), &["bzl", "bazel", "star"]),
    // documents
    (icon!("text" GREY), &["txt", "text", "nfo", "diz"]),
    (icon!("markdown" BLUE), &["md", "markdown", "mdown", "mkd", "mkdn", "mdc", "rmd", "qmd"]),
    (icon!("markdown" YELLOW), &["mdx"]),
    (icon!("tile-outline" LIGHT, "letters-rst" LIGHT), &["rst"]),
    (icon!("tile-outline" GREEN, "letters-org" GREEN), &["org"]),
    (icon!("text" RED), &["adoc", "asciidoc", "textile", "mediawiki", "wiki", "creole", "typ"]),
    (icon!("tile-outline" TEAL, "letters-tex" TEAL), &["tex", "ltx", "sty", "cls", "bst", "dtx", "ins", "latex"]),
    (icon!("book" TEAL), &["bib", "bibtex", "ris", "enl"]),
    (icon!("tile" CRIMSON, "letters-pdf" WHITE), &["pdf", "xps", "oxps"]),
    (icon!("tile" NAVY, "letters-w" WHITE), &[
        "doc", "docx", "docm", "dot", "dotx", "dotm", "odt", "ott", "rtf", "pages", "wpd", "wps", "gdoc", "hwp",
    ]),
    (icon!("tile" FOREST, "letters-x" WHITE), &[
        "xls", "xlsx", "xlsm", "xlsb", "xlt", "xltx", "xltm", "ods", "ots", "numbers", "gsheet", "xlam",
    ]),
    (icon!("tile" RUST, "letters-p" WHITE), &[
        "ppt", "pptx", "pptm", "potx", "pps", "ppsx", "odp", "otp", "gslides",
    ]),
    (icon!("notebook" VIOLET), &["one", "onetoc2", "onepkg"]),
    (icon!("notebook" ORANGE), &["ipynb", "livemd", "zpln"]),
    (icon!("book" ORANGE), &[
        "epub", "mobi", "azw", "azw3", "fb2", "djvu", "djv", "cbz", "cbr", "cb7", "chm", "hlp", "lit",
    ]),
    (icon!("email" SKY), &["eml", "msg", "emlx", "mbox", "pst", "ost", "oft"]),
    (icon!("calendar" RED), &["ics", "ical", "ifb"]),
    (icon!("contact" SKY), &["vcf", "vcard"]),
    (icon!("diagram" TEAL), &[
        "mmd", "mermaid", "puml", "plantuml", "wsd", "gv", "drawio", "dio", "d2", "vsd", "vsdx", "bpmn", "dbml", "uml",
        "excalidraw", "canvas", "xmind", "archimate",
    ]),
    (icon!("patch" GREEN), &["diff", "patch", "rej"]),
    (icon!("license" GOLD), &["license", "lic"]),
    // archives
    (icon!("archive" GOLD), &[
        "zip", "zipx", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "tzst", "lz", "lz4",
        "lzma", "lzo", "z", "br", "cab", "arj", "ace", "lzh", "lha", "cpio", "sit", "sitx", "s7z", "pak", "sz",
        "asar", "zpaq", "squashfs", "tar.gz", "tar.xz", "tar.bz2", "tar.zst",
    ]),
    (icon!("disc" LIGHT), &[
        "iso", "img", "dmg", "vhdx", "vmdk", "vdi", "qcow2", "ova", "ovf", "nrg", "toast", "wim", "esd", "chd", "ccd",
        "cdi", "gdi",
    ]),
    (icon!("box" GOLD), &[
        "nupkg", "snupkg", "gem", "crate", "vsix", "conda", "egg", "aar", "unitypackage", "mcpack", "mcaddon",
    ]),
    // pictures; the others come from `images::EXTENSIONS`
    (icon!("vector" ORANGE), &["svg", "svgz", "eps", "wmf", "emf", "cgm", "dxf", "dwg", "cdr", "odg", "afdesign"]),
    (icon!("image" YELLOW), &["ico", "icns", "cur", "ani"]),
    (icon!("camera" GREEN), &[
        "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "orf", "rw2", "raf", "pef", "srw", "x3f", "3fr",
        "raw", "rwl", "iiq", "erf", "mrw",
    ]),
    (icon!("image" GREEN), &[
        "heics", "jp2", "j2k", "jpf", "jpx", "xcf", "kra", "ora", "clip", "sai", "procreate", "pdn", "xbm", "xpm",
        "pcx", "ktx", "ktx2", "astc", "basis", "pvr", "afphoto", "sgi", "rgbe",
    ]),
    (icon!("tile" 0x1f4e79, "letters-ps" 0x6fc3ff), &["psd", "psb", "psdt", "atn", "abr"]),
    (icon!("tile" 0x5a3512, "letters-ai" 0xffab4a), &["ai", "ait"]),
    (icon!("tile" 0x5a1f3a, "letters-id" 0xff7ab0), &["indd", "indt", "idml", "indb"]),
    (icon!("tile" 0x3b2c6e, "letters-ae" 0xc3a8ff), &["aep", "aepx", "aet", "ffx", "mogrt"]),
    (icon!("tile" 0x3b2c6e, "letters-pr" 0xe0a0ff), &["prproj", "prel"]),
    (icon!("tile" 0x5a1f52, "letters-xd" 0xff8ae8), &["xd"]),
    (icon!("figma" PINK), &["figma", "figjam"]),
    (icon!("diamond" YELLOW), &["sketch"]),
    (icon!("palette" ORANGE), &[
        "ase", "aseprite", "aco", "gpl", "clr", "pal", "act", "cube", "3dl", "icc", "icm", "lut",
    ]),
    // sound and video
    (icon!("audio" PURPLE), &[
        "mp3", "ogg", "oga", "m4a", "m4b", "aac", "wma", "opus", "ac3", "amr", "mka", "spx", "ape", "wv", "mid", "midi",
        "kar", "xm", "s3m",
    ]),
    (icon!("waveform" PURPLE), &[
        "wav", "flac", "aiff", "aif", "aifc", "au", "caf", "bwf", "w64", "pcm", "bank", "wem", "bnk", "fsb", "als",
        "flp", "logicx", "aup", "aup3", "rpp", "cpr", "ptx", "sf2", "sfz", "vst3", "fspro",
    ]),
    (icon!("playlist" PURPLE), &["m3u", "m3u8", "xspf", "wpl", "asx", "mpd"]),
    (icon!("video" PINK), &[
        "mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "flv", "f4v", "mpg", "mpeg", "m2v", "m2ts", "vob", "ogv",
        "3gp", "3g2", "rm", "rmvb", "asf", "divx", "mxf", "bik", "bk2", "usm", "h264", "h265", "hevc", "drp",
        "kdenlive", "veg",
    ]),
    (icon!("subtitles" PINK), &["srt", "vtt", "ass", "ssa", "sub", "sbv", "idx", "ttml", "lrc"]),
    (icon!("font" LIGHT), &[
        "ttf", "otf", "ttc", "otc", "woff", "woff2", "eot", "fnt", "fon", "pfb", "pfm", "afm", "bdf", "pcf", "sfd",
        "glyphs", "ufo", "fontsettings", "spritefont", "dfont",
    ]),
    // 3D
    (icon!("cube" ORANGE), &[
        "obj", "fbx", "gltf", "glb", "stl", "dae", "ply", "3ds", "3mf", "usd", "usda", "usdc", "usdz", "abc", "x3d",
        "wrl", "off", "lwo", "vox", "md2", "md3", "md5mesh", "vrm", "x", "pcd", "bvh", "mdl", "smd",
    ]),
    (icon!("cube-solid" SKY), &[
        "max", "ma", "mb", "c4d", "ztl", "zpr", "hip", "hiplc", "hipnc", "hda", "skp", "3dm", "spp", "sbs", "sbsar",
        "sbsprs", "step", "stp", "iges", "igs", "sldprt", "sldasm", "slddrw", "f3d", "ipt", "iam", "scad", "fcstd",
        "brep", "gcode", "blockbench", "bbmodel",
    ]),
    (icon!("material" ORANGE), &["mtl", "mtlx", "vmat"]),
    (icon!("blender" ORANGE), &["blend", "blend1", "blend2", "blend3"]),
    (icon!("shader" PURPLE), &[
        "glsl", "vert", "frag", "geom", "tesc", "tese", "comp", "vs", "gs", "vsh", "fsh", "gsh", "hlsl", "hlsli", "fx",
        "fxh", "cginc", "cg", "shader", "compute", "raytrace", "metal", "wgsl", "spv", "slang", "usf", "ush", "osl",
        "rgen", "rchit", "rmiss", "cso", "dxil", "metallib",
    ]),
    // game engines
    (icon!("unity" LIGHT), &["unity", "unity3d", "assetbundle", "scenetemplate"]),
    (icon!("cube-solid" BLUE), &["prefab"]),
    (icon!("data" GOLD), &[
        "asset", "lighting", "preset", "rendertexture", "spriteatlas", "spriteatlasv2", "terrainlayer", "guiskin",
        "signal", "playable",
    ]),
    (icon!("material" SKY), &["mat", "physicmaterial", "physicsmaterial2d", "physicsmaterial"]),
    (icon!("video" SKY), &["anim", "controller", "overridecontroller", "mask"]),
    (icon!("waveform" ORANGE), &["mixer"]),
    (icon!("shader" SKY), &["shadergraph", "shadersubgraph", "vfx", "shadervariants", "vfxoperator", "vfxblock"]),
    (icon!("library" PURPLE), &["asmdef", "asmref"]),
    (icon!("template" SKY), &["uxml"]),
    (icon!("palette" SKY), &["uss", "tss"]),
    (icon!("gamepad" SKY), &["inputactions"]),
    (icon!("meta" 0x6f737a), &["meta"]),
    (icon!("unreal" LIGHT), &["uproject", "uplugin", "umap", "upk", "udk", "uc"]),
    (icon!("blueprint" BLUE), &["uasset", "uexp", "ubulk"]),
    (icon!("godot" 0x478cbf, "godot-eyes" WHITE), &["godot", "gd", "gdextension", "gdnlib"]),
    (icon!("scene" SKY), &["tscn", "scn", "escn", "level", "ldtk", "vmap", "bsp"]),
    (icon!("data" SKY), &["tres", "res", "gdns", "import", "uid", "gdc", "pck"]),
    (icon!("shader" BLUE), &["gdshader", "gdshaderinc"]),
    (icon!("gamepad" GREEN), &[
        "yyp", "yy", "gml", "gmx", "gmz", "rbxl", "rbxlx", "rbxm", "rbxmx", "love", "nes", "sfc", "gba", "gbc", "gb",
        "nds", "n64", "z64", "rom", "sav", "tic", "rpgproject", "rxproj", "rvproj2", "c3p", "capx",
    ]),
    // programs
    (icon!("program" BLUE), &[
        "exe", "com", "scr", "app", "appimage", "msc", "cpl", "gadget", "xbe", "xap", "manifest", "appref-ms",
    ]),
    (icon!("installer" BLUE), &[
        "msi", "msix", "msixbundle", "appx", "appxbundle", "msp", "mst", "iss", "nsi", "nsh", "wxs", "wxi", "wixproj",
        "pkg", "flatpak", "flatpakref",
    ]),
    (icon!("installer" RED), &["deb", "rpm", "run", "xbps"]),
    (icon!("library" GREY), &[
        "dll", "so", "dylib", "ocx", "sys", "ax", "winmd", "node", "pyd", "ko", "xll", "mui", "efi", "vxd",
    ]),
    (icon!("object" GREY), &[
        "o", "a", "lib", "pdb", "ilk", "idb", "gch", "pch", "rlib", "rmeta", "dsym", "ncb", "tlog", "beam", "cmi",
        "cmx", "cmo",
    ]),
    (icon!("binary" GREY), &["bin", "dmp", "mdmp", "hprof", "core", "rsrc", "blob"]),
    (icon!("registry" SKY), &["reg", "pol", "admx", "adml", "hiv"]),
    (icon!("shortcut" SKY), &["lnk", "pif"]),
    (icon!("link" SKY), &["url", "webloc", "website"]),
    (icon!("android" GREEN), &["apk", "aab", "apks", "xapk", "dex", "smali", "aidl"]),
    (icon!("apple" GREY), &[
        "ipa", "entitlements", "mobileconfig", "xcconfig", "xcscheme", "xcworkspacedata", "pbxproj", "mobileprovision",
        "provisionprofile", "modulemap", "applescript", "scpt",
    ]),
    // certificates and keys
    (icon!("certificate" GOLD), &["crt", "cer", "cert", "der", "csr", "p7b", "p7c", "p7s", "crl", "spc", "sst"]),
    (icon!("key" GOLD), &[
        "key", "pem", "pub", "ppk", "pfx", "p12", "p8", "jks", "keystore", "bks", "gpg", "pgp", "asc", "sig", "sign",
        "minisig", "snk", "kdbx", "kdb", "ovpn", "age", "jwk", "jwt", "secret", "keytab",
    ]),
    (icon!("lock" YELLOW), &["enc", "crypt", "aes", "vault"]),
    (icon!("binary" GREEN), &["md5", "sha1", "sha256", "sha512", "sfv", "checksum", "sum"]),
    // projects of editors
    (icon!("infinity" PURPLE), &["sln", "slnx", "slnf"]),
    (icon!("window-stack" PURPLE), &[
        "csproj", "vbproj", "fsproj", "vcxproj", "vcproj", "shproj", "sqlproj", "njsproj", "pyproj", "dcproj", "esproj",
        "wapproj", "projitems", "proj", "csproj.user", "vcxproj.user", "vcxproj.filters", "suo", "user", "dsp", "dsw",
        "vstemplate", "ruleset", "runsettings", "pubxml",
    ]),
    (icon!("tile" 0x2f3a55, "letters-ij" 0x7fb2ff), &["iml", "ipr", "iws", "idea", "dotsettings", "dotsettings.user"]),
    (icon!("window-stack" BLUE), &["code-workspace", "code-snippets", "code-profile", "vscodeignore"]),
    (icon!("window-stack" ORANGE), &[
        "sublime-project", "sublime-workspace", "sublime-settings", "sublime-syntax", "tmlanguage", "tmtheme", "kdev4",
        "cbp", "workspace", "project", "classpath", "epf", "geany", "vim", "nvim", "vimrc",
    ]),
    (icon!("tile" FOREST, "letters-qt" WHITE), &["ui", "qml", "qrc", "qss", "pro.user", "qmlproject"]),
    // what is left behind
    (icon!("backup" GREY), &["bak", "backup", "old", "orig", "save", "prev"]),
    (icon!("temporary" GREY), &["tmp", "temp", "swp", "swo", "swn", "cache", "pid", "tsbuildinfo", "eslintcache"]),
    (icon!("download" GREY), &["part", "partial", "crdownload", "download", "aria2", "!ut", "opdownload"]),
    (icon!("download" GREEN), &["torrent", "metalink", "meta4", "nzb"]),
];

/// Written by people: the name tells more about these files than their extension.
const PROSE: &[&[u8]] = &[b"md", b"markdown", b"mdx", b"txt", b"rst", b"adoc", b"asciidoc", b"org", b"html", b"rtf"];

type Table = FxHashMap<&'static [u8], Icon>;

struct Tables {
    names: Table,
    extensions: Table,
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let collect = |rows: &'static [(Icon, &[&str])]| -> Table {
        rows.iter().flat_map(|(icon, keys)| keys.iter().map(|key| (key.as_bytes(), *icon))).collect()
    };
    let mut extensions: Table = collect(EXTENSIONS);
    for extension in images::EXTENSIONS {
        extensions.entry(extension.as_bytes()).or_insert(PICTURE);
    }
    Tables { names: collect(NAMES), extensions }
});

/// No name nor extension of the tables is that long.
const LONGEST: usize = 64;

/// Runs for every row on screen at each frame: it neither allocates nor reads anything.
fn find(name: &str) -> Icon {
    let name: &[u8] = name.as_bytes();
    let mut buffer: [u8; LONGEST] = [0; LONGEST];
    // only the end of a long name matters
    let name: &[u8] = &name[name.len().saturating_sub(LONGEST)..];
    let lower: &mut [u8] = &mut buffer[..name.len()];
    lower.copy_from_slice(name);
    lower.make_ascii_lowercase();
    find_lower(lower).unwrap_or(PLAIN)
}

fn find_lower(name: &[u8]) -> Option<Icon> {
    let Tables { names, extensions }: &Tables = &TABLES;
    if let Some(icon) = names.get(name) {
        return Some(icon);
    }
    let first: usize = memchr::memchr(b'.', name)?;
    let last: usize = memchr::memrchr(b'.', name)?;
    // ".env.local", "vite.config.ts"
    let mut end: usize = last;
    while end > first {
        if let Some(icon) = names.get(&name[..end]) {
            return Some(icon);
        }
        end = memchr::memrchr(b'.', &name[..end])?;
    }
    let start: Option<&Icon> = names.get(&name[..first]);
    if start.is_some() && PROSE.contains(&&name[last + 1..]) {
        return start.copied();
    }
    memchr::memchr_iter(b'.', name).find_map(|dot| extensions.get(&name[dot + 1..])).or(start).copied()
}

/// A drawing with every name and extension that it stands for.
pub struct FileKind {
    icon: Icon,
    keys: Vec<String>,
    /// The same ones, to display.
    pub names: SharedString,
}

impl FileKind {
    pub fn icon(&self) -> AnyElement {
        FileIcon(self.icon).into_any_element()
    }
}

static KINDS: LazyLock<Vec<FileKind>> = LazyLock::new(|| {
    let mut places: FxHashMap<Vec<(&str, u32)>, usize> = FxHashMap::default();
    let mut kinds: Vec<(Icon, Vec<String>)> = Vec::new();
    let mut add = |icon: Icon, keys: Vec<String>| {
        let look: Vec<(&str, u32)> = icon.iter().map(|layer| (layer.path, layer.color)).collect();
        let place: usize = *places.entry(look).or_insert(kinds.len());
        match kinds.get_mut(place) {
            Some((_, known)) => known.extend(keys),
            None => kinds.push((icon, keys)),
        }
    };
    let dotted = |extensions: &[&str]| extensions.iter().map(|extension| format!(".{extension}")).collect();
    for (icon, extensions) in EXTENSIONS {
        add(icon, dotted(extensions));
    }
    let known: &Table = &TABLES.extensions;
    let pictures: Vec<&str> = images::EXTENSIONS
        .iter()
        .copied()
        .filter(|extension| known.get(extension.as_bytes()).is_some_and(|icon| std::ptr::eq(*icon, PICTURE)))
        .collect();
    add(PICTURE, dotted(&pictures));
    for (icon, names) in NAMES {
        add(icon, names.iter().map(|name| (*name).to_owned()).collect());
    }
    add(PLAIN, vec!["any other file".to_owned()]);
    kinds
        .into_iter()
        .map(|(icon, mut keys)| {
            let mut seen: FxHashSet<String> = FxHashSet::default();
            keys.retain(|key| seen.insert(key.clone()));
            let names: SharedString = keys.join("  ").into();
            FileKind { icon, keys, names }
        })
        .collect()
});

/// Every drawing, or the ones that a part of a name in lowercase finds, the closest ones first.
pub fn search(query: &str) -> Vec<&'static FileKind> {
    let query: &str = query.trim().trim_start_matches('*');
    if query.is_empty() { return KINDS.iter().collect(); }
    let rank = |key: &String| match key.find(query)? {
        _ if key.trim_start_matches('.') == query.trim_start_matches('.') => Some(0),
        0 => Some(1),
        1 if key.starts_with('.') => Some(1),
        _ => Some(2),
    };
    let mut found: Vec<(i32, &FileKind)> =
        KINDS.iter().filter_map(|kind| Some((kind.keys.iter().filter_map(rank).min()?, kind))).collect();
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, kind)| kind).collect()
}

/// Paints the layers without an element for each of them.
struct FileIcon(Icon);

impl Element for FileIcon {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style: Style = Style { size: size(SIZE.into(), SIZE.into()), flex_shrink: 0., ..Style::default() };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut Window,
        _: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        for layer in self.0 {
            let path: SharedString = SharedString::new_static(layer.path);
            let color: gpui::Hsla = rgb(layer.color).into();
            let _ = window.paint_svg(bounds, path, Some(layer.content), TransformationMatrix::unit(), color, cx);
        }
    }
}

/// Icon telling the file type apart at a glance, always as wide so that names line up.
pub fn file_icon(name: &str) -> AnyElement {
    FileIcon(find(name)).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Last drawing of an icon, the one that tells the type.
    fn drawing(name: &str) -> &'static str {
        let path: &str = find(name).last().unwrap().path;
        path.strip_prefix("icons/files/").and_then(|path| path.strip_suffix(".svg")).unwrap()
    }

    #[test]
    fn every_drawing_is_listed_once_and_found() {
        let looks: FxHashSet<Vec<(&str, u32)>> =
            KINDS.iter().map(|kind| kind.icon.iter().map(|layer| (layer.path, layer.color)).collect()).collect();
        assert_eq!(looks.len(), KINDS.len());
        assert!(KINDS.iter().all(|kind| !kind.keys.is_empty()));
        assert!(search("rs")[0].keys.contains(&".rs".to_owned()));
        assert!(search("*.rs")[0].keys.contains(&".rs".to_owned()));
        assert!(search("cargo.toml")[0].keys.contains(&"cargo.toml".to_owned()));
        assert!(search("no such type").is_empty());
    }

    #[test]
    fn whole_names_come_first() {
        assert_eq!(drawing("Dockerfile"), "docker");
        assert_eq!(drawing("Cargo.toml"), "crate");
        assert_eq!(drawing("Cargo.lock"), "lock");
        assert_eq!(drawing("package.json"), "npm-letter");
        assert_eq!(drawing("CMakeLists.txt"), "cmake-base");
        assert_eq!(drawing(".gitignore"), "git");
        assert_eq!(drawing("other.toml"), "toml");
        assert_eq!(drawing("other.json"), "braces");
    }

    #[test]
    fn names_can_be_followed_by_something() {
        assert_eq!(drawing(".env.production.local"), "letters-env");
        assert_eq!(drawing("vite.config.ts"), "bolt");
        assert_eq!(drawing(".eslintrc.cjs"), "hexagons");
        assert_eq!(drawing("Dockerfile.dev"), "docker");
        assert_eq!(drawing("README.fr.md"), "readme");
        assert_eq!(drawing("LICENSE"), "license");
        assert_eq!(drawing("LICENSE.txt"), "license");
        // the language tells more than the name
        assert_eq!(drawing("license.rs"), "rust");
        assert_eq!(drawing("history.ts"), "letters-ts");
    }

    #[test]
    fn longest_extension_wins() {
        assert_eq!(find("index.ts")[0].path, "icons/files/tile.svg");
        assert_eq!(find("index.d.ts")[0].path, "icons/files/tile-outline.svg");
        assert_eq!(drawing("app.spec.ts"), "flask");
        assert_eq!(drawing("app.test.js"), "flask");
        assert_eq!(drawing("page.blade.php"), "template");
        assert_eq!(drawing("page.php"), "php-letters");
        assert_eq!(drawing("some.long.name.of.a.file.tar.gz"), "archive");
    }

    #[test]
    fn case_does_not_matter() {
        assert_eq!(drawing("MAIN.RS"), "rust");
        assert_eq!(drawing("Photo.JPG"), "image");
        assert_eq!(drawing("dockerFILE"), "docker");
        assert_eq!(drawing("ReadMe.MD"), "readme");
    }

    #[test]
    fn unknown_names_have_the_plain_icon() {
        for name in ["", ".", "..", "name", "rs", "name.", "name.unknown", ".hidden", "é", "日本語.日本"] {
            assert_eq!(drawing(name), "file", "{name}");
        }
    }

    #[test]
    fn long_names_keep_their_extension() {
        assert_eq!(drawing(&format!("{}.rs", "é".repeat(200))), "rust");
        assert_eq!(drawing(&"a".repeat(500)), "file");
    }

    #[test]
    fn every_picture_has_an_icon() {
        for extension in images::EXTENSIONS {
            assert_ne!(drawing(&format!("name.{extension}")), "file", "{extension}");
        }
    }

    #[test]
    fn tables_are_sound() {
        for rows in [NAMES, EXTENSIONS] {
            let mut seen: FxHashSet<&str> = FxHashSet::default();
            for key in rows.iter().flat_map(|(_, keys)| keys.iter()) {
                assert!(seen.insert(key), "{key} is there twice");
                assert!(key.len() < LONGEST && *key == key.to_lowercase(), "{key} can never be found");
            }
            assert!(rows.iter().all(|(_, keys)| !keys.is_empty()));
        }
    }

    #[test]
    fn every_drawing_is_used() {
        let used: FxHashSet<&str> =
            NAMES.iter().chain(EXTENSIONS).flat_map(|(icon, _)| icon.iter()).map(|layer| layer.path).collect();
        for entry in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/icons/files")).unwrap() {
            let name: String = entry.unwrap().file_name().into_string().unwrap();
            let path: String = format!("icons/files/{name}");
            assert!(path == PLAIN[0].path || used.contains(path.as_str()), "{name} is never drawn");
        }
    }
}
