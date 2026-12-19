plugins {
    kotlin("jvm") version "2.4.10"
    application
}

repositories {
    mavenCentral()
}

application {
    mainClass.set("hyperdrive.conformance.MainKt")
}

tasks.named<JavaExec>("run") {
    args(
        project.findProperty("vectorsFile")?.toString()
            ?: "../test_vectors/hdp_v1_vectors.json",
    )
}
