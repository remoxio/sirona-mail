import jetbrains.buildServer.configs.kotlin.*
import jetbrains.buildServer.configs.kotlin.buildSteps.script
import jetbrains.buildServer.configs.kotlin.triggers.vcs

version = "2026.2"

project {
    description = "Sirona Mail: mail, calendar and contacts client"

    buildType(Check("Linux", "Linux"))
    buildType(Check("Windows", "Windows"))
    buildType(Check("macOS", "Mac OS X"))
}

class Check(platform: String, os: String) : BuildType({
    id(platform)
    name = platform
    description = "Licence policy, clippy and tests on $platform"

    vcs {
        root(DslContext.settingsRoot)
    }

    requirements {
        contains("teamcity.agent.jvm.os.name", os)
    }

    steps {
        listOf(
            "Licences" to "cargo deny check licenses",
            "Clippy" to "cargo clippy --all-targets -- -D warnings",
            "Test" to "cargo test",
        ).forEach { (label, command) ->
            script {
                name = label
                scriptContent = if (os == "Windows") command else "export PATH=\"\$HOME/.cargo/bin:\$PATH\"\n$command"
            }
        }
    }

    triggers {
        vcs {}
    }
})
