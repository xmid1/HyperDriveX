# HyperDrive X — تقرير الفحص الشامل والمشاكل والثغرات وما ينقص المشروع

> تاريخ التقرير: **2026-12-18**  
> النطاق: فحص كامل للطبقات الأربع (`protocol/`, `shared/`, `android/`, `windows/`, `driver/`, `scripts/`, `docs/`) + نتيجة التجربة الفعلية الأولى على جهاز أندرويد حقيقي.  
> **تحديث المتابعة (نفس اليوم، 2026-12-18):** بعد الفحص نُفّذت إصلاحات وتحديثات موثّقة في **القسم 9** في نهاية الملف (إصلاح البنود الحرجة #1 و#6 و#7 و#8، عزل `install.sh` الدخيل، تحديث التوثيق، كتابة مصدر درايفر `HyperDriveVmd` وسكربتات التثبيت، إعادة بناء الخدمة وسطح المكتب، ونجاح 198 اختبار Rust على ويندوز). الأقسام 1–8 أدناه تبقى كسجل أصلي لحظة الفحص.
> **تحديث المتابعة الثالث (2026-12-19):** أُضيف هدف iSCSI محلي داخلي (`windows/iscsi`) وتكامله مع الخدمة وسطح المكتب وتنقّل التبديل، مع **296 اختبار Rust ناجحاً** على ويندوز (منها 61 لهدف iSCSI و27 للخدمة). التفاصيل الكاملة في **القسم 10** في نهاية الملف.
> **تحديث المتابعة الرابع (2026-12-19 — تجربة ميدانية):** وصل `service.log` + تشخيصات Desktop من تجربة المستخدم: الخدمة بوضع `--console`، اقتران واتصال `ACTIVE` عبر ADB forward (`127.0.0.1:41443`) بمخزن 1 GiB، هدف iSCSI يعمل على `127.0.0.1:3260`، `active_sessions=1`، `logins=3`، `logouts=2`، `scsi_commands=41326`، `reads=27721`، `writes=13222`، `flushes=2`، `unmaps=0`، `rejected_logins=0`، `protocol_errors=0`. أفاد المستخدم ببناء APK عبر Codespaces وتهيئة GPT/NTFS وتشغيل Counter-Strike 1.6 من القرص. التفاصيل وما بقي غير مُتحقق في **القسم 11** أدناه.
> **تحديث المتابعة الخامس (2026-12-19 — متانة HDP):** أُغلقت فجوات البروتوكول المتوسطة في HDP (معالجة `ERROR` أثناء المصافحة، `observe_sequence` بعد فحص الحالة/`session_id`، تحقق AUTH ومعرّفات الطلب وفصل domain الـexporter، حد `max_payload` على الحمولة المُعاد تجميعها في `PARTIAL`، `SESSION_RESET` في `SUSPENDED` فقط، عدم تخزين الأخطاء العابرة، ورفض `DISCONNECT`/`ERROR` باتجاه response) مع **313 اختبار Rust ناجحاً** (منها 71 لـ`hdp` و48 لـ`session`). التفاصيل في **القسم 12**؛ أُغلق بند نظافة الأسرار/HKDF في تحديث المتابعة السادس — **القسم 13**.
> **تحديث المتابعة السادس (2026-12-20 — نظافة الأسرار، HKDF، وتحقق النقل الآمن):** أُضيف Zeroize/ZeroizeOnDrop لأنواع AUTH ومفاتيح الخزنة، وتحويل اشتقاق مفاتيح الحقب إلى RFC 5869 HKDF-SHA256، وتصفير حزم الهوية، وتحقق تطابق مفتاح `DeviceIdentity` مع الشهادة، وإخفاء حقول الاقتران مع حدّ فشل لكل IP، وتصفير بيانات `RemoteReadResult`/`VaultReadResult` في `Debug`. النتيجة المحلية: **324 اختبار Rust ناجحاً** (`hdp` 72، `encryption` 20، `control-api` 7، `secure-transport` 16) مع fmt/clippy/release؛ ثنائيات release محلية جديدة غير موقّعة وغير منشورة، ولم تُعَد اختبارات الدخان عليها. التفاصيل في **القسم 13**.
> **تحديث المتابعة السابع (2026-12-20 — نبضات HDP وإعادة الاتصال بـ`SESSION_RESET`):** فُعّلت النبضات في عميل Windows (2 ث/10 ث)، وأُضيف `maintain()` و`ensure_ready()` وإعادة اتصال كسولة مع TLS مثبّت و`SESSION_RESET` + bootstrap تحافظ على الجلسة، وربط الخدمة بدورة الصيانة دون تعطيل حلقة الخدمة، وتوزيع أول إطار في نقل أندرويد بين `HELLO` الجديد و`SESSION_RESET` للجلسة المعلّقة. الفشل أثناء العملية الجارية يُبلَّغ بصدق دون إعادة إرسال خفية، ورفض إعادة الضبط نهائي. النتيجة المحلية: **330 اختبار Rust ناجحاً** (`android/transport` 5، `windows/connection` 5، `windows/service` 28 منها 8 runtime) مع fmt/clippy/release؛ خدمة `hyperdrive-service.exe` = 2,874,880 بايت. التفاصيل في **القسم 14**.
> **تحديث المتابعة الثامن (2026-12-20 — تقوية Control Server):** أُضيف رفض عناوين non-loopback داخل `ControlServer::start_with_config` قبل bind، وحدّ للاتصالات المتزامنة/الخيوط (16 افتراضياً) مع رد busy وإغلاق عند التشبع، ومحدّد معدّل ثابت النافذة للتوكنات الخاطئة لكل IP/عام (5 لكل IP و32 عام لكل 60 ثانية، بحد أقصى 64 IP متتبع) مع استعادة بعد النافذة. التوكن الصحيح يُقبل دائماً ولا يُعيد ضبط النافذة، وJSON المصادقة المشوّه لا يُحسب. النتيجة المحلية: **338 اختبار Rust ناجحاً** (`windows/service` 36: وحدة 19 منها 5 control-server + `iscsi` 5 + runtime 11 + legacy 1) مع fmt/clippy/release؛ `hyperdrive-service.exe` = 2,895,872 بايت (SHA-256 `CBE8DB54F427DB6FA5980306F0B3FCE9D9CBEE560591B18ADFB8BEAB57E3C2FE`)، ولم تُعَد اختبارات الدخان. التفاصيل في **القسم 15**.
> **تحديث المتابعة التاسع (2026-12-20 — تقوية نقل أندرويد وحدود JNI):** أُنشئت عمال اتصال متزامنة bounded (سقف 16) مع ربط wildcard مزدوج IPv6/IPv4، وساعات `Instant` أحادية للعروض/المضيف، وقراءات TLS/اقتران قابلة للإلغاء، وحماية `guard_jni` لكل صادرات JNI الـ34، وترتيب دورة حياة يمنع سباق الإغلاق/بدء النقل، ولينتات تعكس مساحة العمل مع `unsafe_code = "deny"` و`#[allow(unsafe_code)]` على أغلفة JNI فقط. النتيجة المحلية: **348 اختبار Rust ناجحاً** (`android/transport` 13: وحدة 3 + loopback 10؛ `android/jni` 6: وحدة 2 + host 4) مع fmt/clippy/release؛ `hyperdrive-service.exe` = 2,895,872 بايت (SHA-256 `0F4FCDF00592A309A5084CC3847EEA49C457000997116BC9A42042AF3C3ED643`)، و`hyperdrive_android.dll` المحلي 2,185,216 بايت (ليس `.so` أندرويد)، ولم تُعَد اختبارات الدخان. التفاصيل في **القسم 16**.
> **تحديث المتابعة العاشر (2026-12-20 — المرتكز الخارجي، إعادة التشفير rekey، وتنظيف الفشل وعزل القديم):** أُضيفت واجهات مرتكز رتيب خارجي اختيارية (`RollbackAnchor` / `AnchorRecord` / `AnchorFile` المرجعي بسجل 84 بايت `HDXANCH1` وSHA-256 واستبدال ذرّي)، ودوال create/open المرتبطة بالمرتكز التي ترفض المرتكز الموجود مسبقاً/المفقود/الغريب (`AnchorMismatch`) أو التراجع عن أي من `generation`/`last_txn`/`nonce_high_water` (`RollbackDetected`) وتُحدّث المرتكز للأمام. أُضيف `rekey_with_key`/`rekey_with_password` لتدوير المخزن المشفّر كاملاً إلى حقبة `key_epoch + 1` بملح/تحقق جديدين وتسلسلات غير متصاعدة تبدأ أعلى high-water الدائم، مع إعادة كتابة كل الكتل المعيّنة (بما فيها الـoverlay المتسخ) وcheckpoint في ملف مؤقت بنفس المجلد ثم استبدال ذرّي (مع `NotEncrypted` للنصي و`Encryption` لمفتاح غير صالح قبل أي تعديل). أصبح إنشاء/إعادة التشفير يستخدمان حارس `PendingFile` (إغلاق وإزالة الملف الجزئي/المؤقت عند الفشل قبل نقطة الالتزام)، مع ترتيب كتابة/مزامنة صريح واختبارات حقن أعطال/كتابة ممزقة/فشل sync في `file_io.rs` (للاختبار فقط). عُزلت `KeyHierarchy`/`Vault`/HKDF في `windows/encryption/src/legacy.rs` (`hyperdrive_encryption::legacy`، دون إعادة تصدير عليا) و`Service` الاصطناعي في `windows/service/src/legacy.rs` (`hyperdrive_service::legacy::Service`) مع تحديث الاستيرادات. النتيجة المحلية: **364 اختبار Rust ناجحاً** (`android/storage-engine` 55: وحدة 13 + `service` 4 + `store` 38؛ `encryption` 20 و`service` 36 بلا تغيير في العدد) مع fmt/clippy/release؛ `hyperdrive-service.exe` = 2,899,968 بايت (SHA-256 `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`)، و`hyperdrive-desktop.exe` = 7,499,776 بايت (SHA-256 `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`)، و`hyperdrive_android.dll` المحلي = 2,188,288 بايت (SHA-256 `79C56E810750C7EE143CA760A1C4BCFEF4033CF6D7B72534E4506A7C0BA49FFD`، وليس `.so` أندرويد)، ولم تُعَد اختبارات الدخان. التفاصيل في **القسم 17**.
> **تحديث المتابعة الحادي عشر (2026-12-20 — ربط format-v2 بـJNI أندرويد وتدفق مفتاح الحجم الملفوف بـKeystore):** أُضيفت في `android/jni` واجهة `NativeHost::open_encrypted` (تتحقق من مفتاح 32 بايت بالضبط قبل لمس المسار برسالة `NativeError::InvalidArgument("volume key must be 32 bytes")` ولا تُدخل بايتات المفتاح في الأخطاء)، وتنسخ المفتاح القادم من JNI إلى `Zeroizing<Vec<u8>>` (اعتماد `zeroize = "1.9"`)، مع حاصرات حالة `is_encrypted()`/`key_epoch()` (0 للقديم/غير المتاح)/`format_version()` (1 أو 2، و0 عند الخطأ). أُضيفت 4 صادرات إضافية فقط: `nativeOpenServerEncrypted` (وسائط الفتح الـ12 السابقة + `byte[] volumeKey` خلفية)، `nativeEncrypted`، `nativeKeyEpoch`، `nativeStoreFormatVersion`؛ المجموع **38 تصديراً** (21 مضيف + 17 نقل) كلها داخل `guard_jni`، مع إبقاء سلوك `NativeOpenConfig`/`NativeError`/`NativeHost::open` والصادرات الـ34 السابقة، و`NativeBridge.java` يعكس الأسماء/الواصفات الـ38 (تدقيق مصدر فقط؛ لم يُترجم أو يُستدعَ عبر JVM هنا). في تطبيق أندرويد أُضيف `VolumeKeyStore.kt` للف مفتاح حجم عشوائي غير صفري 256 بت بمفتاح Android Keystore AES-256-GCM (الاسم المستعار `hyperdrive_volume_wrapping_key`، تفضيلات `hyperdrive_secrets`/`wrapped_volume_key`، كتلة Base64 بطول 62 بايت `[version=1, iv_len=12, iv(12), ciphertext(32+16)]`، AAD `HDX-VOLUME-KEY-V1`)، و`HyperDriveService.openHost` ينشئ/يحمّل المفتاح الملفوف للمخازن الجديدة ويفتحها عبر `nativeOpenServerEncrypted` مع تصفير مصفوفة Java في `finally`، أما المخزن القديم بلا مفتاح ملفوف فيبقى على مسار `nativeOpenServer` النصي v1 (لا ترحيل صامت ولا رجوع بين الوضعين)؛ و`eraseStore` يحذف المخزن ويمسح المفتاح الملفوف ويدوّر disk UUID (مع حفظ ذرّي متحقق في `StorageFiles.kt`)، و`MainActivity` يعرض صفّي صيغة المخزن وحقبة المفتاح ونصوصاً أمينة، مع حقول `encrypted`/`keyEpoch`/`storeFormatVersion` في اللقطة. النتيجة المحلية: **367 اختبار Rust ناجحاً، 0 فاشل، 0 متجاهل** (`android/jni` 9: وحدة 3 + host 6؛ صافي +3 اختبارات للمفتاح الخاطئ الطول قبل لمس المسار، وفتح/كتابة/FUA/إغلاق/إعادة فتح/استعلامات، وأخطاء المفتاح الخاطئ/الوضع، ورفض الإنشاء فوق ملف موجود دون إفساده) مع fmt/clippy/release؛ `hyperdrive-service.exe` و`hyperdrive-desktop.exe` دون تغيير في البصمات؛ `target/release/hyperdrive_android.dll` المحلي = 2,217,984 بايت (SHA-256 `BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`، وليس `.so` أندرويد)؛ ولم تُعَد اختبارات الدخان. تعديلات Kotlin/Java **غير مترجمة هنا**، ولم تُستدعَ الصادرات الـ38 عبر JVM/جهاز، ولا يوجد اختبار Keystore/انقطاع طاقة على جهاز، ولا NDK `.so`/APK جديد؛ المرتكزات/rekey ما زالت غير موصولة بالتطبيق، وترحيل v1→v2 غير منفّذ. التفاصيل في **القسم 18**.
> **تحديث المتابعة الثاني عشر (2026-12-20 — CI عبر GitHub Actions والتحقق المحلي من golden vectors وJVM):** أُضيف أول workflow في `.github/workflows/ci.yml` (دفع إلى `main` وPR و`workflow_dispatch`، صلاحيات `contents: read` فقط، إلغاء التشغيلات المتزامنة لكل ref) بأربع وظائف: `rust-lint` على Ubuntu (تثبيت stable مع rustfmt/clippy، `cargo fmt --all -- --check`، `cargo clippy --workspace --all-targets -- -D warnings`، وتطابق golden vectors عبر `cargo run -q -p hdp --example gen_vectors` مع `protocol/test_vectors/hdp_v1_vectors.json`)؛ `rust-test` بمصفوفة Ubuntu/Windows (`fail-fast: false`): Ubuntu يشغّل `cargo test --workspace --exclude hyperdrive-service` (اختبارات الخدمة معتمدة على DPAPI الويندوزي؛ الحزمة تُبنى وتُفحص) وWindows يشغّل كامل `cargo test --workspace` + clippy إضافي، وكلاهما يبني release، وWindows يرفع `hyperdrive-windows-unsigned-testbuild` (7 أيام، غير موقّع/للاختبار فقط)؛ `jvm-conformance` على Ubuntu مع Temurin Java 17 و`bash android/gradlew -p protocol/jvm-conformance --no-daemon --console=plain run`؛ و`android-debug-apk` على Ubuntu مع Java 17 وأهداف Rust الثلاثة و`cargo-ndk` وSDK 36/build-tools 36.0.0 مع تثبيت NDK احتياطياً ثم `bash android/build-native.sh` و`testDebugUnitTest` و`assembleDebug` ورفع `hyperdrive-debug-apk-testonly` (14 يوماً، debug/test-only). أُصلحت أيضاً أعداد قديمة في `scripts/test.sh` (324→367) و`scripts/check-env.sh` (18→19 حزمة) وحُدّثت الوثائق. **لم يُشغَّل الـworkflow على GitHub-hosted runners بعد ولا يوجد أي run/status/artifact على GitHub**؛ التحقق المحلي فقط: `actionlint` 1.7.12 بلا ملاحظات، وPython 3.13 `yaml.safe_load` (4 وظائف)، وتطابق golden vectors بايت-لبايت، وتشغيل `android\gradlew.bat -p protocol\jvm-conformance --no-daemon --console=plain run` عبر wrapper (Gradle 9.8.2، OpenJDK 17.0.19): `PASS: 28 HDP v1 vectors decoded and re-encoded with the JVM CRC32C implementation` و`BUILD SUCCESSFUL in 2m 17s`؛ وأُعيد تشغيل فحوص Rust المحلية دون تغيير كود Rust (**367 اختباراً، 0 فاشل، 0 متجاهل**) مع fmt/clippy/release وثنائيات release دون تغيير في البصمات. تطبيق أندرويد Kotlin/Compose ما زال غير مترجم هنا، ولم يُبنَ `.so`/APK ولا اختُبر جهاز/Keystore/انقطاع طاقة، ولا WDK/SCM/VM. التفاصيل في **القسم 19**.

> **تحديثات لاحقة (2026-12-21 إلى 2026-12-30):** جرت اختبارات إضافية على VM ويندوز 11 اختباري قابل للتدمير (بما فيها الدرايفر الحقيقي 0.3.1 بتوقيع اختباري فقط)، ونُفّذت ETW FPS monitor وPhone Resources وGame Optimizer/Frame Lab وTRIM/UNMAP وقرص GPT/NTFS حقيقي مقابل محاكي هاتف اختباري بملفات عادية. التفاصيل الدقيقة والحدود المتبقية في `BUILD_STATUS.md` و`TEST_RESULTS.md` و`KNOWN_LIMITATIONS.md`؛ الأقسام أدناه تبقى سجلاً تاريخياً بتاريخ كل تحديث.

---

## 1. ملخص تنفيذي وحالة المشروع الفعلية (لحظة الفحص)

- **التوثيق الحالي متأخر عن الكود:** `README.md` و`docs/BUILD_STATUS.md` و`docs/KNOWN_LIMITATIONS.md` تذكر أنه لا يوجد `windows/service` ولا `windows/desktop` ولا `dpapi` ولا `IOCTL ABI` ولا تشفير مدمج، وأن عدد الاختبارات `157`.
- **الواقع في الكود:**
  - يضم الـ workspace **18 حزمة Rust** (+ `protocol/hdp/fuzz` مستقل) و**194 اختبار `#[test]`** + **7 اختبارات JUnit** + **28 متجه تطابق JVM**.
  - توجد **خدمة ويندوز فعلية** (`windows/service`) و**واجهة سطح مكتب** (`windows/desktop` مبنية بـ `eframe 0.38`) و`windows/dpapi` و`shared/control-api` و`shared/windows-abi` وترويسة [hyperdrive_ioctl.h](../driver/interfaces/hyperdrive_ioctl.h).
  - **تشفير المخزن `Format v2`** مدمج بالفعل داخل `android/storage-engine` ومُستخدم فعلياً من `windows/service` (الـ Vault المحلي)، لكنه غير موصول بعد بـ `android/jni` ولا `android/server` ولا تطبيق أندرويد.
  - **لا يوجد كود درايفر نواة ويندوز** (`.c` / `.cpp` / `.inf` / `.sys`) حتى الآن، لذلك لا يظهر الهاتف كقرص حقيقي (`E:` في Disk Management).
  - **لا يوجد مجلد `.git`** في جذر المشروع (`NO_GIT_REPO`).

### ما تم إثباته وتحديثه في 2026-12-18
- [x] **إصلاح مشكلة اللصق (`Ctrl+V`) في تطبيق ويندوز:** تمت إضافة ميزة `"clipboard"` في [windows/desktop/Cargo.toml](../windows/desktop/Cargo.toml) (أُضيف `arboard v3.7.0` و`clipboard-win v5.5.0`) وإعادة بناء `target/release/hyperdrive-desktop.exe`.
- [x] **بناء APK أندرويد حديث:** تم بناء `libhyperdrive_android.so` (للمعماريات الثلاث) و`app-debug.apk` بنجاح عبر GitHub Codespaces (`cargo-ndk 4.1.2` + `Gradle 9.8.2`).
- [x] **تجربة عملية ناجحة على هاتف حقيقي:** اقتران واتصال عبر `TLS 1.3` مثبت الشهادة + `HDP AUTH` + `adb forward tcp:38541 tcp:38541` (`Session state: ACTIVE`, `1 GiB` sparse / `262144 × 4096`)، ثم `Write pattern` → `Read` (تطابق 4096 بايت) → `Flush` (`committed 1`, `allocated 4.0kb`, `capacity 1.00gb`).

---

## 2. المشاكل والثغرات الحرجة / العالية (Critical & High)

| # | الخطورة | الموقع | المشكلة | الإصلاح المطلوب |
| --- | --- | --- | --- | --- |
| 1 | **حرجة (فقدان بيانات)** | `windows/cache/src/lib.rs` | **✅ أُصلح في تحديث المتابعة (القسم 9).** كان `Cache::insert_write` يحذف أقدم مفتاح عند امتلاء `write_back` حتى لو كان `durable == false`، ولا يُبطل إدخالات `read` المتقاطعة. | أُضيف `WriteBackFull`، الإخلاء للأقدم الدائم فقط، إبطال قراءات `read` المتقاطعة، فحص overflow لـ `lba + block_count`، واختبارات جديدة. |
| 2 | **عالية (OOM / DoS)** | `protocol/hdp/src/session/server.rs` | **✅ أُصلح في تحديث المتابعة الثاني (القسم 10).** الإدخالات المثبّتة (`pinned = true`: `BlockWrite`, `SessionClose`, `SessionReset`) كانت تتجاوز حدّي `duplicate_capacity` و`duplicate_cache_bytes` خلال نافذة 30 ثانية. | أصبحت الذاكرة المثبّتة محدودة بسقف صلب مع إرجاع `BUSY`/backpressure عند الامتلاء + اختبارات في `session.rs`. |
| 3 | **عالية (عطل سلامة بروتوكول)** | `protocol/hdp/src/session/server.rs` | **✅ أُصلح في تحديث المتابعة الثاني (القسم 10).** كان `BlockWrite` يرفع `highest_request_id` قبل قبول التخزين، فتُرفض إعادة المحاولة بعد `BUSY`/`NOT_READY`. | لم يعد يُرفع `highest_request_id` إلا بعد قبول الطلب فعلياً + اختبار انحدار. |
| 4 | **عالية (تشفير AES-GCM)** | `android/storage-engine/src/crypto.rs` | **✅ أُصلح في تحديث المتابعة الثاني (القسم 10).** كان تدفق nonces يعتمد على `u64` عشوائي بدون حالة دائمة (خطر birthday bound). | عدّاد رتيب موحّد لكل المخزن، يُحجز بدفعات 65,536 ويُثبَّت موقّعاً (HMAC-SHA256) في السوبربلوكين قبل الاستخدام؛ الاستعادة تأخذ أعلى high-water من كل السوبربلوكات/الـcheckpoints/سجلات الـjournal المصادَق عليها. (يبقى خطر rollback للملف كاملاً موثّقاً.) |
| 5 | **عالية (تلاعب صامت)** | `android/storage-engine/src/format.rs` و`store.rs` | **✅ أُصلح في تحديث المتابعة الثاني (القسم 10).** كان `Checkpoint` في v2 بلا تشفير/مصادقة (SHA-256 غير مفتاحي فقط) والـsuperblock بلا MAC. | checkpoint v2 مشفّر ومصادَق بـ AES-256-GCM مع ربط AAD بالهوية/الجيل/المعاملة/السعة/الطول/التسلسل؛ السوبربلوك v2 موقّع بـ HMAC-SHA256 عبر `nonce_high_water` وكل الترويسة؛ اختبارات عبث/تراجع في `store.rs`. |
| 6 | **عالية (Panic / OOM)** | `android/storage-engine/src/format.rs` | **✅ أُصلح في تحديث المتابعة (القسم 9).** كانت `decode_txn` تستدعي `Vec::with_capacity(op_count)` قبل التحقق من أن `op_count * 20 <= remaining`. | أُضيف فحص `op_count > reader.remaining() / 20` قبل التخصيص + `Reader::remaining()` + اختبار وحدة. |
| 7 | **عالية (تسريب أسرار)** | `shared/control-api/src/lib.rs` | **✅ أُصلح في تحديث المتابعة (القسم 9).** `connect_loopback` كانت ترتّب loopback أولاً فقط ولا تمنع العناوين الخارجية. | أصبحت تُرشّح النتائج إلى `is_loopback()` فقط وترفض غير المحلي بـ `InvalidAddress` قبل الاتصال + اختبار للعناوين `192.0.2.10` و`[2001:db8::1]` و`8.8.8.8`. |
| 8 | **عالية (Arithmetic Overflow)** | `shared/windows-abi/src/lib.rs` | **✅ أُصلح في تحديث المتابعة (القسم 9).** كانت `HdxRequestHeader::validate()` تفحص `lba.checked_add(...)` لـ `READ` و`UNMAP` وتنساه لـ `HDX_OP_WRITE`. | أُضيف الفحص لـ `HDX_OP_WRITE` + تأكيدات في اختبار roundtrip (حالة overflow وحالة الحد الصحيح). |

---

## 3. المشاكل والثغرات المتوسطة (Medium)

### أ) البروتوكول والمكتبات المشتركة (`protocol/` و`shared/`)
- [x] **`ClientSession` معالجة رفض `HELLO` بـ `Error` (✅ أُصلح في تحديث المتابعة الخامس — القسم 12):** كان `Error` في حالة `HelloSent` يسقط بـ `InvalidState`. الآن أُضيف `ClientEvent::HandshakeRejected { error }` مع تحقق من `request_id` (الصحيح → `HandshakeRejected` ثم `Failed`، وغير الصحيح/الصفري → `UnexpectedRequestId`/`ZeroRequestId`)، وأخطاء `OPEN_SENT` تُميّز `AuthFailed` من `OpenRejected`، و`windows/translator` يحوّل `HandshakeRejected` إلى `SessionUnavailable`.
- [x] **`observe_sequence` يعمل مبكراً جداً (✅ أُصلح — القسم 12):** أصبح بعد فحص الحالة الطرفية وحدّ الحمولة و`session_id` المتوقع، و`ZeroSequence`/`SequenceOverflow` ينقلان الجلسة إلى `Failed` وينظّفان الطلبات المعلّقة؛ الجلسات الطرفية ترفض الإطارات.
- [x] **فجوات تحقق في مصادقة `AUTH` (✅ أُصلحت — القسم 12):**
  - `handle_auth_challenge` يتحقق من `request_id == hello_request_id`؛ وإعادة التحدي في `OpenSent` تعيد إرسال `AUTH_RESPONSE` و`SESSION_OPEN` المخزّنين بنفس المعرفات/الحمولات مع `REQUEST | RETRANSMIT` وتسلسل جديد، والتحدي المتغيّر → `PayloadMismatch`.
  - `handle_handshake_error` يخزّن ويتحقق من `hello_request_id` و`auth_request_id` و`open_request_id`.
  - الخادم يتحقق من `client_features & auth_feature(auth.method()) != 0` في HELLO و`AUTH_RESPONSE`، ويرسل `ERROR UNAUTHENTICATED` واحداً (بمعرف HELLO) ثم يفشل عند غياب البت.
  - `ClientConfig.features` و`ServerConfig.server_features` ترفضان أي بت من `AUTH_FEATURE_MASK` بـ `InvalidConfiguration` (بتات AUTH تأتي فقط من `with_auth`).
  - domain النص method 2 أصبح `HDX-HDP-AUTH-TLS-EXPORTER-TRANSCRIPT-V1` منفصلاً عن label الـexporter `HDX-HDP-AUTH-TLS-EXPORTER-V1` (مع اختبار وحدة).
- [x] **`PARTIAL` و`max_payload` (✅ أُصلح — القسم 12):** الحد المتفاوض عليه يحكم كل إطار والحمولة المنطقية بعد إعادة التجميع معاً؛ `validate_logical_payload` في العميل والخادم يرفض التجاوز بـ `LimitExceeded { field: "logical payload" }`، و`next_frames` في الخادم يعيد إطاراً واحداً فقط ويرفض الاستجابة الأكبر مع إبقاء الطلب المعلّق؛ لا يمكن تجاوز الحد بتقسيم حمولة كبيرة إلى إطارات `PARTIAL` صغيرة.
- [x] **ثغرات طفيفة أخرى في `server.rs` (✅ أُصلحت — القسم 12):**
  - `SESSION_RESET` يُقبل فقط في `SUSPENDED` ويُرفض في `ACTIVE` بـ `InvalidState`.
  - `respond_error` يستخدم `is_transient_error(code)` فيختار `CachePolicy::Skip` ويسجّل `remember_retryable_write` للكتابات، فتُنفَّذ إعادة المحاولة بدل إرجاع الخطأ المخزّن (`TIMEOUT`/`TRANSPORT_ERROR`).
  - فحص `is_response()` أصبح بعد Hello/AuthResponse/SessionOpen وقبل `Disconnect`/`Error`، فيرفض `DISCONNECT`/`ERROR` باتجاه response بـ `UnexpectedMessage`.
- [x] **ثغرات نظافة أسرار في `shared/` و`protocol/` (✅ أُصلحت — القسم 13):**
  - `AuthKey`/`ClientAuth`/`ServerAuth` (`protocol/hdp/src/session/auth.rs`) تطبّق `Zeroize`/`ZeroizeOnDrop`، وأُزيل `Copy` عن `ClientAuth`/`ServerAuth` وتُقترض مفاتيح الإعداد بدل نقلها.
  - `DeviceIdentity::to_bundle()` تُرجع `Zeroizing<Vec<u8>>`، و`from_bundle` يلفّ المفتاح الخاص بذاكرة مصفّرة، و`from_der`/`from_der_parts` يقرآن المفتاح من عرض مستعار دون نسخة إضافية (نسخة `private_key()` الموثقة تُصفّرها rustls).
  - `PairingRequest` (وحقول `PairingOffer`) صارت خاصة مع accessors و`Zeroizing` للتوكن و`Debug` يطبع `<redacted>`.
  - `RemoteReadResult` و`VaultReadResult` (`shared/control-api/src/lib.rs`) تطبعان `data: "<redacted>"` في `Debug`.
- [x] **فجوات `shared/secure-transport` (✅ أُصلحت — القسم 13):**
  - `DeviceIdentity::from_der` يتحقق من قابلية تحليل الشهادة والمفتاح ومن تطابق المفتاح العام باستخدام `rustls::sign::CertifiedKey::keys_match` (عدم تطابق → `InvalidPrivateKey`، شهادة غير صالحة → `InvalidCertificate`).
  - حد فشل لكل IP في `PairingServer`: خمس محاولات فاشلة من عنوان واحد تحجبه ضمن نافذة 30 ثانية دون استهلاك العرض، وخمس عناوين مختلفة تُبطل العرض؛ المفتاح المخزن `counted_global` يمنع احتساب العنوان نفسه مرتين.
  - الطلبات المشوّهة/غير المدعومة/`SelfPairing` تُحتسب في `record_rejected_request` وتُعاد لها حالة `InvalidToken`/`UnsupportedVersion`/`TooManyAttempts` بدل `NoActiveOffer` المضلّلة.
  - حقول `PairingOffer` و`PairingRequest` خاصة مع accessors، فلا يمكن تعديل الـendpoint بعد التحقق من `validate_endpoint`.

### ب) مكونات أندرويد (`android/`)
- [ ] **خادم `android/transport` أحادي الخيط (DoS / حجب متبادل):** `android/transport/src/lib.rs:323-348` يخدم handshakes والاقتران وجلسة HDP على خيط واحد بالتسلسل. اتصال معلّق يعطّل الجميع 10–20 ثانية، وجلسة نشطة تمنع اقتران جهاز جديد، و`shutdown()` قد يتجمّد 10–20 ثانية.
- [ ] **خطر ANR في `HyperDriveService.kt`:** العمليات الثقيلة (`openHost`, `refresh` كل 500ms بنحو 22 استدعاء JNI + `commit()`, `stopSharing`, `forgetPairedClients`, `eraseStore`, `onDestroy`) تعمل جميعها على الخيط الرئيسي (Main Thread).
- [ ] **سباق دورة حياة JNI وغياب `catch_unwind`:**
  - `android/jni/src/transport.rs:159-174` vs `lib.rs:309-316`: استدعاء `nativeCloseServer` بالتزامن مع `start_transport_inner` قد يترك `TransportServer` يتيماً يقفل ملف التخزين.
  - غياب `std::panic::catch_unwind` حول جميع دوال `extern "system"` (أي panic عبر JNI يسبّب إغلاقاً فورياً/UB).
  - `android/jni/Cargo.toml` لا يرث `[lints] workspace = true` وبالتالي لا يفرض `unsafe_code = "forbid"`.
- [ ] **مشاكل جاهزية Android 15/16 (`targetSdk = 36`):**
  - `MainActivity.kt` لا تستدعي `enableEdgeToEdge()` ولا تطبّق `systemBarsPadding()` / `imePadding()` (المحتوى قد يتداخل مع شريط الحالة/التنقل).
  - `AndroidManifest.xml` يحدد `allowBackup="false"` لكن بدون `android:dataExtractionRules` (نقل جهاز-لجهاز على API 31+ قد ينسخ `hyperdrive_secrets` دون مفتاح Keystore).
  - لا يوجد `release` buildType ولا `R8/ProGuard` (مع keep rules لـ `NativeBridge`) ولا `signingConfigs`.
- [ ] **أخطاء منطقية وUX في `android/app`:**
  - واجهة المستخدم تسمح بتفعيل **`Read-only` و`Allow TRIM` معاً** ثم يفشل التشغيل عند Rust (`StorageService::new`).
  - `StatusPill` تعرض `"Running"` باللون الأخضر حتى لو فشل تشغيل TLS (`transportError != null`).
  - زر البدء يعطّل فتح مخزن موجود إذا كان حقل السعة غير صالح رغم أن السعة القديمة ثابتة.
  - نسخ رمز `HDX1:` إلى الحافظة لا يضبط `ClipDescription.EXTRA_IS_SENSITIVE`.
  - `StorageFiles.kt:50-57`: يرجع بصمت للتخزين الداخلي إذا غاب الخارجي (قد ينشئ صورة ثانية بنفس `disk_uuid`).
  - `IdentityStore.kt`: لا يتحقق من `ivLength == 12` ولا يربط AAD بإصدار الـ blob ولا يعالج `KeyPermanentlyInvalidatedException`.
  - `forgetPairedClients()` تمسح البصمات قبل إعادة تشغيل النقل (قد تفشل وتترك الخادم متوقفاً)، وإعادة التشغيل تغيّر المنفذ العشوائي.
  - `eraseStore()` لا تدوّر `disk_uuid`، و`updateNotificationLocked()` لا تُحدَّث عند الاقتران أو تغيّر الأخطاء لاحقاً.
  - `PairingStore` تُسقط `paired_at_ms` إلى `0` عند عبور JNI ولا ترفض السجلات الصفرية عند `save()`.
- [ ] **ثغرات `android/storage-engine` و`android/server`:**
  - `store.rs`: كتابة Superblock A ثم B بدون `sync_data()` بينهما، و`create_internal` لا يحذف الملف الجزئي عند الفشل، والـ `TRIM` لا ينفذ hole-punching فعلياً لتحرير المساحة.
  - `store.rs:306,551-574` و`windows/encryption/src/lib.rs:317`: نسخ `[u8; 32]` للمفاتيح على الـ stack غير مصفّرة.
  - `service.rs:145-220`: لا تفرض `device_info.max_request_blocks` في `read`/`write`/`deallocate`، وتُرجع جميع أخطاء التشفير كـ `INTEGRITY_ERROR`.
  - `server/host.rs`: لا يكشف دالة `flush()` / `checkpoint()` ولا ينفذها عند الإغلاق أو قطع الاتصال (خلافاً لما تقوله الوثائق).
  - `jni/src/lib.rs:99-115`: يأخذ `serial` عند إعادة الفتح من إعدادات المتصل لا من `disk_uuid` المخزن على القرص.

### ج) مكونات ويندوز (`windows/`)
- [x] **`KeyHierarchy` و`Vault` بدون `ZeroizeOnDrop` (✅ أُصلح — القسم 13):** `windows/encryption/src/lib.rs` تطبّق `Zeroize`/`ZeroizeOnDrop` لـ`KeyHierarchy`/`Vault`، و`derive_data_key` تستخدم RFC 5869 HKDF-SHA256 بملح `HDX-DATA-KEY-SALT-V1` ومعلومات `HDX-DATA-KEY-V1 || epoch_le` (مع ملاحظة تغيّر المفاتيح المشتقة عن بناء SHA-256 السابق؛ الدوال مساعدات in-memory/legacy بلا توافق اشتقاق محفوظ).
- [ ] **مخاطر وتناقضات في `windows/service`:**
  - `control_server.rs:114`: توليد Thread غير محدود لكل اتصال TCP محلي (DoS)، ولا يوجد تقييد لمحاولات Token الخاطئة، ولا يتحقق `ControlServer::start` بنفسه من `addr.ip().is_loopback()`.
  - `runtime.rs:569-573`: **الـ Heartbeat معطّل بالكامل** (`heartbeat_interval_ms: 0, heartbeat_timeout_ms: 0`)، لذا لا يُكتشف الانقطاع الصامت إلا عند محاولة I/O.
  - `driver_ioctl.rs:531-549`: إذا أعادت `execute_driver_packet` خطأ (`Truncated`/`ZeroRequestId`)، تُسقط الحزمة دون إكمالها للسائق.
  - `vault.rs:251-266`: تمرير `password: None, use_dpapi: false` يسقط بصمت إلى وضع `DPAPI` بدلاً من إرجاع خطأ تحقق.
  - `runtime.rs:76,186`: الحقل `driver_bridge_active` يُحدّث ولا يُقرأ أو يُعرض في `StatusReport` أبداً.
  - `runtime.rs:244`: `ready.total_blocks.max(1)` قد يخفي سعة صفرية خاطئة.
  - `main.rs:249-252`: شرط `if !Arc::ptr_eq(&active_stop, &stop)` فارغ (no-op).
- [ ] **عيوب في `windows/desktop/src/main.rs`:**
  - **مشكلة التباين البصري (لوحظت في التجربة الفعلية):** تظهر الواجهة بخلفية فاتحة مع نص أخضر/رمادي فاتح ضعيف القراءة رغم استدعاء `cc.egui_ctx.set_visuals(egui::Visuals::dark())` (تحقق من سلوك الثيم في `eframe 0.38` و`system_theme` واضبط ألواناً واضحة للتباين في الوضعين).
  - **تجمّد دوّار `Connecting...`:** عند فشل إنشاء خيط العامل (`main.rs:1432-1437`) يبقى `self.connecting = true` للأبد.
  - **غياب تأكيد قبل العمليات المدمّرة:** زرا `Forget` و`Unmap (TRIM)` يُنفّذان فوراً بضغطة واحدة.
  - `start_connect` لا تمنع إدخال عنوان غير loopback قبل الاتصال.
  - ثوابت `BLOCK_SIZE = 4096` و`MAX_IO_BLOCKS = 1024` مكتوبة يدوياً ولا تحترم قيم الجلسة الفعلية (`max_request_blocks`).
  - تناقض التسمية `"DPAPI (current Windows user)"` (`main.rs:1084`) مع الوصف الذي يشير لحساب الخدمة (`LocalSystem`).
  - التوقيتات (`paired_at_ms`, `last_connected_ms`, `timestamp_ms`) تُعرض كأرقام مللي ثانية خام.
  - `Allocated blocks` في تبويب `Status` لا يُحدَّث بعد الكتابة لأنه مأخوذ من لقطة بدء الجلسة (`ready_info`) فقط.
  - `token_override` و`vault_password` و`vault_unlock_password` و`pairing_offer` محفوظة كـ `String` عادي بدون `Zeroize`.
- [ ] **قيود `windows/connection` و`windows/translator`:**
  - `PinnedConnection` يعالج عملية واحدة فقط بالتسلسل (`submit_and_wait`) ولا يدعم `pipelining` ولا `close()` ولا `reconnect()` / `SESSION_RESET`.
  - مفتاح `TLS exporter` (`connection/src/lib.rs:174`) لا يُصفّر يدوياً بعد `ClientAuth::tls_exporter`.
  - `Translator` ينفذ عملية منطقية واحدة نشطة في كل مرة (التوازي داخل أجزاء نفس العملية فقط).

---

## 4. مشاكل منخفضة الخطورة وديون معمارية وتنظيمية (Low & Debt)

- [x] **ملف دخيل في جذر المشروع (عُولج في تحديث المتابعة):** [install.sh](../install.sh) (61.5 KB، 1030 سطراً) كان سكربت تثبيت **Polygate Linux installer** (`B3hnamR/Polygate`) ولا يمت لـ HyperDrive X بصلة. لم يُنفَّذ إطلاقاً؛ نُقل إلى `installer/quarantine/foreign-polygate-install.sh.txt` مع `README.md` (SHA-256 `6A970DF5…7DF8DA`) واستُبدل `install.sh` بسكربت POSIX محلي آمن لـ fmt/clippy/test/build فقط.
- [x] **توثيق متقادم ومتضارب (حُدّث في تحديث المتابعة):**
  - `README.md`, `docs/BUILD_STATUS.md`, `docs/KNOWN_LIMITATIONS.md`, `docs/ARCHITECTURE.md`, `docs/SECURITY_MODEL.md`, `docs/TEST_RESULTS.md`, `docs/INSTALLATION_GUIDE.md`, `docs/DRIVER_DESIGN.md`, `docs/BLOCK_STORE_FORMAT.md`, `windows/README.md`, `shared/README.md`, `driver/README.md`, و`android/README.md`/`docs/ANDROID_STORAGE.md`/`docs/PERFORMANCE_RESULTS.md`/`docs/HDP_SPECIFICATION.md` حُدّثت لتعكس `windows/service`, `windows/desktop`, `windows/dpapi`, `shared/control-api`, `shared/windows-abi`, `storage-engine v2`, الدرايفر والسكربتات، وعدد الاختبارات الحقيقي (`198` على ويندوز).
  - بقي `protocol/specification/README.md` و`protocol/schemas/hdp_v1_messages.json` متأخرين (لم يُعدّلا بعد).
- [ ] **تداخل تبعيات معكوس بين أندرويد وويندوز:**
  - `android/storage-engine` تعتمد على `../../windows/encryption` (حتى بناء أندرويد يحتاج مجلد `windows/`!).
  - `windows/service` تعتمد على `../../android/storage-engine`.
  - **الحل:** نقل `encryption` و`storage-engine` إلى `shared/`.
- [ ] **تكرار/كود غير مستخدم:**
  - `windows/bridge` (contract عام) منفصل وغير مستخدم من `windows/service` التي تستخدم `driver_bridge.rs` فوق `shared/windows-abi`.
  - `windows/service::Service` (القديم الاصطناعي) منفصل عن `Runtime`.
  - 4 دوال JNI غير مستدعاة من Kotlin (`nativeFeed`, `nativePoll`, `nativeTransportLost`, `nativeDisconnect`).
  - دالة ميتة `_assert_typed_reader` في `control_server.rs:266`، وفرع `if` فارغ في `shared/windows-abi/src/lib.rs:771`.
- [ ] **عدم اتساق الإعدادات الافتراضية والأداء:**
  - حجم الـ journal/checkpoint: `64 MiB` في `storage-engine` مقابل `4 MiB / 4 MiB` في `HyperDriveService.kt` و`4 MiB / 1 MiB` في `vault.rs`.
  - الفتحة المشفّرة في v2 بحجم `4120` بايت (غير محاذية لصفحات `4096`).
  - خريطة التخصيص `BTreeMap<u64, u64>` لكل كتلة 4 KiB ومسح خطي في `allocate_physical` غير عمليين لسعات كبيرة/ممتلئة.
  - `android/transport` يستمع على IPv4 فقط (`0.0.0.0:0`)، ويستخدم `SystemTime` بدلاً من monotonic clock لمهلة الاقتران، ويستيقظ كل `20ms` في وضع الخمول.
  - `windows/dpapi` و`windows/service` تغيّران `unsafe_code` من `forbid` إلى `deny` (مقبول ومبرَّر للـ Win32 FFI، ويفضّل إبقاء كل كتل `unsafe` موثقة ومحصورة في وحدتين فقط كما هو الآن).
- [ ] **فجوات المتجهات والتوافق (`protocol/`):**
  - `hdp_v1_vectors.json` لا يتضمن الطلبات الفارغة الثلاثة ولا أعلام `PARTIAL`/`RETRANSMIT`/`URGENT`، وقيمة `auth_response.proof` وهمية (`[0x44; 32]`).
  - `protocol/jvm-conformance` يستخدم `Kotlin 2.4.10` (مقابل `2.5.0` في أندرويد)، ولا يفك تشفير الـ typed payloads، و`Json.kt` تفشل مع `u64 > i64::MAX`.
- [x] **انعدام نظام التحكم بالإصدارات (✅ عُولج):** أُنشئ مستودع `.git` ورُبط بـ `https://github.com/xmid1/HyperDriveX` (`main`) مع سجل commits؛ آخر دفعة بروتوكول/أمان نُشرت على `origin main` (التفاصيل في القسم 13).
- [ ] **بناء أندرويد على ويندوز:** [android/build-native.sh](../android/build-native.sh) بصيغة `bash` فقط بدون مكافئ PowerShell، ولا يتحقق من وجود مجلد `ndk` أو إصدار `27.2.12479018`.

---

## 5. ما هو ناقص بالكامل ليصبح المنتج جاهزاً للاستخدام الفعلي

### 1. قرص حقيقي في ويندوز (`E:` / Disk Management / NTFS)
- [ ] **تعريف النواة `Storport Virtual Miniport` (`HyperDriveVmd`) — كُتب المصدر في تحديث المتابعة لكنه غير مُتحقق منه:** أُضيف `driver/virtual_disk/{driver.c,scsi.c,service.c,hyperdrive_vmd.h}` و`driver/interfaces/hyperdrive_ioctl.h` و`driver/HyperDriveVmd.inf` و`.vcxproj`/`.sln` وسكربتات build/sign/install/uninstall و`driver/vm-test-plan.md`. لم يُبنَ بعد بـ WDK حقيقي ولا رُكّب ولا اختُبر في VM معزولة مع `testsigning` و`Driver Verifier`؛ يبقى توقيع Microsoft للإنتاج غير موجود. (تم فحص C syntactically فقط بـ MSVC مع stub headers.)
- [x] *(اختياري ومؤقت للمختبر فقط)* **هدف `iSCSI` محلي** (`127.0.0.1:3260`) للتركيب عبر iSCSI Initiator المدمج بدون درايفر غير موقّع وبدون تعطيل Secure Boot. — **نُفّذ لاحقاً في القسم 10 كهدف داخلي مستقل `windows/iscsi` (لا فوق `control-api`) ومختبر فقط بـ initiator داخلي على loopback؛ لم يُختبر بـ Microsoft Initiator الحقيقي ولا NTFS.**
- [ ] واجهة إدارة أقراص حقيقية في `windows/desktop` (تركيب/فصل القرص، حالة الدرايفر الفعلية `driver_bridge_active`، إحصاءات النقل والأداء) بدل تبويبات اختبار الـ Hexdump الحالية. — **ملاحظة:** سطح المكتب الآن مبني فعلاً (Status / Pair & Connect / Remote Disk / Encrypted Vault / Logs) لكنه ما زال بلا إدارة أقراص/NTFS حقيقية أو عرض لحالة الدرايفر، وفيه فجوات التباين/التأكيد المذكورة أعلاه.

### 2. تطبيق أندرويد متكامل وآمن
- [ ] ربط **تشفير المخزن `v2`** داخل `android/jni` و`android/server` و`android/app`، مع تغليف مفتاح الحجم بـ `Android Keystore` وتكامل `migration.rs`.
- [ ] تنفيذ `flush()`/`checkpoint()` تلقائياً عند الإغلاق الآمن والانقطاع.
- [ ] فحص **المساحة الحرة الفعلية (`StatFs`)** واحتياطي أمان (5% مثلاً) لمنع امتلاء الهاتف.
- [ ] دعم **SAF picker** (اختيار مكان تخزين مخصص) مع اختبار الأداء.
- [ ] اقتران متقدم: **QR Code / ماسح كاميرا + SAS**، واكتشاف تلقائي (**mDNS / Discovery**).
- [ ] إدارة أجهزة وصلاحيات حقيقية: **اسم وصلاحيات وتاريخ لكل كمبيوتر**، إلغاء جهاز واحد (بدون نسيان الكل وبدون تغيير المنفذ)، قائمة **الجلسات النشطة مع زر فصل**، و**سجل وصول**.
- [ ] واجهة مساعدة لتوصيل **USB Tethering / ADB forwarding** وتثبيت/تتبع موارد الخادم (`foreground service` على أجهزة OEM مختلفة وبطارية/wake-lock).
- [ ] إعدادات **Release build** و**R8/ProGuard** و**أيقونة تكيفية** (`mipmap-anydpi-v26`) ونقل النصوص إلى `strings.xml`.

### 3. الشبكة والأداء والاستمرارية في ويندوز
- [ ] تفعيل **Heartbeat** واكتشاف الانقطاع وإعادة الاتصال التلقائي باستخدام **`SESSION_RESET`**.
- [ ] دعم **توازي الطلبات (Pipelining)** داخل `windows/connection` و`windows/translator` (حالياً عملية واحدة بالمرة).
- [ ] دمج **`windows/transport`** (اختيار الحامل التكيفي والهجرة التلقائية والـ chunk sizing) مع `windows/service`.
- [ ] دمج **`windows/cache`** (بعد إصلاح ثغرة فقدان البيانات!) في مسار الخدمة الفعلي مع سياسة إبطال واضحة.
- [ ] حماية واجهة الدرايفر وواجهة التحكم بوصف أمان (**ACL / Security Descriptor**) صارم بحيث لا يصل لها إلا المستخدم/الخدمة المصرّح لها.
- [ ] مثبّتات (Installers)، توقيع رقمي للثنائيات، وخط تحديث آمن. — **جزئياً:** كُتبت `install.ps1` و`installer/*.ps1` (خدمة + سطح مكتب + درايفر اختياري) لكنها لم تُنفّذ elevated بعد؛ لا يوجد توقيع رقمي للثنائيات ولا تحديث آمن.

### 4. الأمان والمراجعة المستقلة والاختبارات والـ CI
- [ ] **مراجعة أمنية مستقلة** للبروتوكول المقترح `HDP AUTH` وتصميم الاقتران/الـ TLS وتوليد nonces وتكامل التشفير.
- [x] **HKDF القياسي:** التحول من `Sha256(wrapping_key || epoch)` إلى RFC 5869 HKDF-SHA256 في `derive_data_key` (أُنجز في القسم 13؛ يغيّر المفاتيح المشتقة عن البناء السابق، والدوال in-memory/legacy بلا توافق اشتقاق محفوظ).
- [ ] استكشاف مفاتيح TLS غير قابلة للتصدير في Keystore/CNG (لم يُنفّذ بعد).
- [ ] اختبارات ناقصة:
  - [ ] اختبارات `Java_*` حقيقية لـ `android/jni` (وليس `NativeHost` فقط).
  - [ ] اختبارات جهاز/محاكي `androidTest/` (Keystore، Foreground Service، Compose، صلاحيات، انقطاع طاقة حقيقي).
  - [ ] اختبارات `ControlClient` و`windows/desktop`.
  - [ ] اختبارات انحدار للثغرات الحرجة (`BlockWrite + BUSY`، تجاوز حد pinned cache، `op_count` الخبيث، `HDX_OP_WRITE` overflow، `connect_loopback`، منع إخلاء الكتابات غير الـ durable).
  - [ ] **Fuzzing مطوّل** يشمل تسلسل الجلسات و`AUTH` و`PARTIAL` و`storage-engine` metadata و`windows-abi`.
  - [ ] اختبارات حقن أعطال (فصل كابل/Wi-Fi أثناء الكتابة، قتل العملية، امتلاء القرص/السجل) و**قياسات أداء فعلية** (`diskspd` / `fio` / `iperf3`).
- [ ] **CI/CD (GitHub Actions):** فحص `fmt`, `clippy`, `test`, `jvm-conformance`, وبناء APK تلقائياً مع حفظ الـ Artifacts.

---

## 6. ملخص الاختبارات الحالية (مقابل التوثيق)

> **محدّث في تحديث المتابعة:** العدد الفعلي الآن **198 اختبار Rust ناجح على ويندوز** بعد إضافة 4 اختبارات (`connect_loopback`، `decode_txn`، واختبارَي cache) وتأكيدات إضافية في اختبار `windows-abi`. الجدول أدناه يوضح التوزيع الجديد.

| الطبقة | العدد الفعلي (بعد الإصلاحات) | ما ينقصه |
| --- | ---: | --- |
| `protocol/hdp` | 51 | اختبار `BlockWrite + BUSY` وfuzzing للجلسات |
| `shared/*` (control-api 4، windows-abi 8، secure-transport 11، hdp-io 2) | 25 | اختبارات `ControlClient` الإضافية (اتصال/مصادقة)؛ اختبار `HDX_OP_WRITE` overflow أُضيف |
| `android/*` (Rust: storage 31، server 5، jni 4، transport 3) | 43 | اختبارات `Java_*` JNI و`transport.rs` المتزامن وتدقيق v2 أعمق |
| `android/app` (JUnit) | 7 (تاريخي على Linux) | لا توجد `androidTest/` على الجهاز |
| `windows/*` (translator 8، transport 11، connection 2، bridge 19، cache 7، dpapi 2، encryption 16، service 14، desktop 0) | 79 | لا توجد اختبارات لـ `windows/desktop`؛ اختبارا `dpapi` يعملان على Windows فقط |
| `protocol/jvm-conformance` | 28 vector (تاريخي على Linux) | فحص payloads وأعلام `PARTIAL`/`RETRANSMIT`/`URGENT` |
| **الإجمالي** | **198 Rust على Windows + 7 JUnit + 28 JVM vector تاريخياً على Linux** | *(الرقم القديم في التوثيق السابق كان 157)* |

> **ملاحظة (تحديث 2026-12-20):** الجدول أعلاه سجل تاريخي لتحديث 2026-12-18 (198 اختباراً). الأعداد الحالية بعد تحديثات iSCSI وHDP ونظافة الأسرار/HKDF وإعادة الاتصال وتقوية control server بلغت **338 اختباراً**، ثم رفعها تحديث نقل أندرويد/JNI إلى **348 اختباراً**، ثم رفعها تحديث المخزن (المرتكز الخارجي/rekey/تنظيف الفشل/عزل القديم) إلى **364 اختباراً**، ثم رفعها تحديث ربط format-v2 بـJNI وتدفق مفتاح الحجم الملفوف بـKeystore إلى **367 اختباراً** موزعة في `docs/TEST_RESULTS.md` و**الأقسام 13.2 و14.2 و15.2 و16.2 و17.2 و18.2** أدناه، ثم ثبتها تحديث CI/التحقق المحلي من golden vectors وJVM عند **367 اختباراً** (دون تغيير كود Rust) مع تحقق محلي للـworkflow وتشغيل `protocol/jvm-conformance` (28 متجهاً) — **القسم 19.2** أدناه.

*(تم تشغيل `cargo test --workspace` فعلياً في تحديث المتابعة: 198 passed / 0 failed، مع fmt وclippy وبناء release وsmoke للخدمة وسطح المكتب؛ التفاصيل في `docs/TEST_RESULTS.md`.)*

---

## 7. خطة الإصلاح المقترحة على مراحل

1. **المرحلة A — إصلاحات السلامة الحرجة (فوراً قبل أي بيانات حقيقية):**
   - البنود `#1` إلى `#8` في القسم 2، مع كتابة اختبارات انحدار لكل بند.
   - **الحالة بعد تحديث المتابعة الثاني:** أُصلحت البنود `#1` إلى `#8` كلها مع اختبارات. يبقى ما دونها من بنود القسم 3 (المتوسطة) وما بعدها.
2. **المرحلة B — التنظيف والثبات والتجربة اليومية:**
   - حذف/عزل `install.sh` الدخيل وتحديث ملفات التوثيق وإنشاء مستودع `.git` نظيف.
     - **نُفّذ:** عزل `install.sh` واستبداله + تحديث التوثيق الرئيسي؛ أُنشئ مستودع `.git` ورُبط بـ GitHub (`origin/main`).
   - إصلاح تباين ألوان `hyperdrive-desktop` وتجمّد `Connecting...` ونوافذ التأكيد. — **لم يُنفّذ بعد.**
   - تفعيل Heartbeat وحدود الاتصالات في `windows/service` وفرض `is_loopback` في `control-api`. — **نُفّذ فرض `is_loopback` في `control-api` فقط؛ Heartbeat/حدود الاتصالات لم تُنفّذ.**
   - إصلاح `Read-only + Allow TRIM` و`StatusPill` و`enableEdgeToEdge` و`dataExtractionRules` وتشغيل عمليات `HyperDriveService.kt` خارج Main Thread. — **لم يُنفّذ بعد.**
3. **المرحلة C — فك التداخل المعماري وتقوية التشفير:**
   - نقل `encryption` و`storage-engine` إلى `shared/`. — **لم يُنفّذ.**
   - إضافة `ZeroizeOnDrop` لـ `KeyHierarchy`/`Vault`/`to_bundle()`/`AuthKey`/`PairingRequest` + HKDF-SHA256. — **نُفّذ في القسم 13** (`to_bundle()` تُرجع `Zeroizing<Vec<u8>>` بدل نوع يطبّق `Drop` بنفسه، وبقية الأنواع تطبّق `ZeroizeOnDrop`).
   - ربط تشفير `v2` (بعد إصلاح الـ nonce والـ Checkpoint) داخل تطبيق أندرويد. — **لم يُنفّذ** (v2 موجود ومختبر في `storage-engine` ويُستخدم في خزنة خدمة ويندوز فقط).
4. **المرحلة D — تحويل الهاتف إلى قرص حقيقي (`E:` / NTFS):**
   - خيار سريع وآمن للاختبار: هدف **iSCSI Target** محلي مع `iscsicpl.exe`/iSCSI Initiator المدمج. — **نُفّذ لاحقاً كهدف داخلي `windows/iscsi` في القسم 10 ومختبر محلياً فقط؛ اختبار Microsoft Initiator الحقيقي وNTFS ما زال غير مُتحقق.**
   - المسار النهائي: كتابة وبناء واختبار **`Storport Virtual Miniport`** في Windows 11 VM معزولة مع `Driver Verifier`، ثم خطة التوقيع الإنتاجي من Microsoft. — **كُتب المصدر والـ INF ومشروع WDK والسكربتات و`driver/vm-test-plan.md`**؛ لم يُبنَ بـ WDK حقيقي ولم يُثبَّت ولم يُختبر في VM بعد.
5. **المرحلة E — الأداء، الأمان المستقل، والـ CI:**
   - Pipelining في `connection`/`translator`، دمج `windows/transport`، اكتشاف تلقائي وQR، مراجعة أمنية مستقلة، واختبارات أعطال وقياسات أداء حقيقية. — **لم يُنفّذ بعد.**

---

## 8. ملاحظة إضافية ظهرت أثناء تحديث التوثيق (ثغرة جديدة محتملة)

- **صلاحية `control.token` لكل مستخدمي الجهاز:** سكربت التثبيت `installer/install-service.ps1` يضبط ACL لمجلد البيانات بحيث يملك `SYSTEM` و`Administrators` صلاحية كاملة و`Users` صلاحية قراءة/تنفيذ، ويمنح `control.token` صلاحية قراءة لـ `Users` (لكي يستطيع تطبيق سطح المكتب الاتصال بالخدمة). النتيجة أن **أي مستخدم محلي** يستطيع قراءة التوكن وإرسال أوامر للخدمة (بما فيها القراءة/الكتابة من الخزنة المفتوحة أو استخدام الاتصال البعيد النشط). هذا مقبول تقريبياً لجهاز مستخدم واحد لكنه ليس آمناً متعدد المستخدمين. الحل المطلوب: مصادقة لكل مستخدم/قناة IPC مقيّدة بجلسة المستخدم أو تشغيل سطح المكتب تحت نفس حساب الخدمة، مع تقييد معدل المحاولات وحد أعلى للاتصالات. وُثّقت هذه النقطة في `docs/SECURITY_MODEL.md` و`docs/KNOWN_LIMITATIONS.md`. لم يُعدَّل كود التثبيت في هذه الجولة.

---

## 9. تحديث المتابعة بعد الفحص (2026-12-18 — نفس اليوم)

نُفّذت الأعمال التالية بعد كتابة التقرير أعلاه، وبقيت البنود غير المنفذة مفتوحة صراحةً:

### 9.1 ما أُنجز
- **إصلاح البنود الحرجة `#1` و`#6` و`#7` و`#8` مع اختبارات:**
  - `#1` `windows/cache`: إخلاء الإدخالات الدائمة فقط، `CacheError::WriteBackFull` عند الامتلاء بكتابات غير مفرّغة، إبطال قراءات `read` المتقاطعة عند الكتابة، فحص overflow لـ `lba + block_count`، واختباران جديدان (المجموع 7).
  - `#6` `android/storage-engine/src/format.rs`: فحص `op_count` مقابل `remaining / 20` قبل `Vec::with_capacity` + `Reader::remaining()` + اختبار `decode_txn_rejects_impossible_op_counts_before_allocation`.
  - `#7` `shared/control-api`: `connect_loopback` تُرشّح إلى `is_loopback()` فقط وترفض غير المحلي قبل الاتصال + اختبار `connect_rejects_non_loopback_endpoints_before_dialing`.
  - `#8` `shared/windows-abi`: فحص `lba.checked_add` لـ `HDX_OP_WRITE` + تأكيدات في اختبار roundtrip.
- **عزل `install.sh` الدخيل:** نُقل إلى `installer/quarantine/foreign-polygate-install.sh.txt` (61,586 بايت، 974 سطراً، SHA-256 `6A970DF5417C0ABFF624380BBA8C1D1E2577028ED7B1FB811278CBC2CB7DF8DA`) مع `installer/quarantine/README.md`؛ لم يُنفَّذ ولا يجب تشغيله. استُبدل الجذر بـ `install.sh` آمن (fmt/clippy/test/build release + طباعة تعليمات ويندوز فقط، بدون تنزيلات أو تعديل نظام). أُضيف `/artifacts/` و`*.sys` إلى `.gitignore`.
- **كتابة طبقة الدرايفر (غير مُتحقق منها):**
  - `driver/interfaces/hyperdrive_ioctl.h` (ABI v1: IOCTL `0x0004D038`، envelope 16 بايت، request/completion header 64 بايت، device config 112، state 64، version 40، أوامر 1..5).
  - `driver/virtual_disk/hyperdrive_vmd.h`, `driver.c`, `scsi.c`, `service.c`: Storport VMiniport بـ LUN واحد وطابور عمق 1، قطاعات 4096 بايت فقط، أوامر SCSI متزامنة (TUR، REQUEST SENSE، INQUIRY + VPD، READ CAPACITY 10/16، MODE SENSE 6/10، START STOP، REPORT LUNS، VERIFY 6/10/12/16) وغير متزامنة (READ/WRITE 6/10/12/16، SYNCHRONIZE CACHE 10/16، UNMAP)، تحقق كامل من حزم الإكمال وتحويل الحالات إلى sense، وعدّادات completions/failures.
  - `driver/HyperDriveVmd.inf` (SCSIAdapter، `ROOT\HYPERDRIVEVMD`، خدمة `HyperDriveVmd`، NTamd64/NTarm64)، `HyperDriveVmd.vcxproj`/`.Common.props`/`.sln`، وسكربتات `build-driver.ps1` و`sign-driver-test.ps1` (لـ VM مؤقتة فقط) و`install-driver.ps1` و`uninstall-driver.ps1`، و`driver/vm-test-plan.md`.
  - **حدود التحقق:** فحص C نحوي/تحذيري فقط عبر MSVC `cl.exe /c /W4 /WX /D_AMD64_` مع stub headers مكتوبة يدوياً؛ لا يوجد بناء WDK حقيقي، لا link مع `storport.lib`، لا Inf2Cat، لا توقيع، لا تثبيت، ولا اختبار VM. حد الطابور 1، دعم 4096 فقط، ولا shared ring.
- **الخدمة وسطح المكتب (مبنية ومُختبرة جزئياً):**
  - `hyperdrive-service.exe` (2,629,120 بايت) و`hyperdrive-desktop.exe` (7,261,184 بايت) بُنيَا release في 2026-12-18 21:17:55.
  - `windows/service`: CLI كامل (`--console`، `--data-dir`، `--bind-addr`، `--driver-bridge`، `--run-seconds`)، خدمة SCM باسم `HyperDriveXService`، هوية DPAPI، سجل أجهزة مقترنة، اتصال TLS 1.3 + HDP AUTH، API تحكم loopback بتوكن، خزنة v2 محلية، وجسر الدرايفر (`driver_bridge.rs` + `driver_ioctl.rs`).
  - `windows/desktop`: تطبيق `eframe`/`egui 0.38` بتبويبات Status / Pair & Connect / Remote Disk / Encrypted Vault / Logs.
  - **Smoke:** الخدمة `--console` أنشأت `vault/` و`config.json` و`control.token` و`identity.dpapi` و`service.log` وخرجت 0؛ جسر الدرايفر مع جهاز غير موجود سجّل خطأ Windows 2 وخرج 0 (على بناء سابق، الكود لم يتغير)؛ سطح المكتب فتح نافذة `HyperDrive X` واستجاب وأُغلق بنظافة. سكربتات PowerShell تجتاز parser وحارس غير المسؤول (exit 1) ولم تُنفّذ elevated.
- **سكربتات المثبّت:** `installer/install-service.ps1`, `uninstall-service.ps1`, `deploy-desktop.ps1`, و`install.ps1` الجذري (تثبيت الخدمة + سطح المكتب + خيار `-WithDriver` الذي يفعّل جسر الدرايفر). لم تُنفّذ فعلياً.
- **تحديث التوثيق بالكامل:** `README.md`، `windows/README.md`، `shared/README.md`، `driver/README.md`، `docs/BLOCK_STORE_FORMAT.md` (v1 + v2)، `docs/DRIVER_DESIGN.md`، `docs/BUILD_STATUS.md`، `docs/TEST_RESULTS.md`، `docs/KNOWN_LIMITATIONS.md`، `docs/ARCHITECTURE.md`، `docs/SECURITY_MODEL.md`، `docs/INSTALLATION_GUIDE.md`، وتصحيح أرقام/حالات قديمة في `android/README.md` و`docs/ANDROID_STORAGE.md` و`docs/PERFORMANCE_RESULTS.md` و`docs/HDP_SPECIFICATION.md`.
- **التحقق الفعلي على ويندوز (2026-12-18):**
  - `cargo fmt --all -- --check`: ناجح.
  - `cargo clippy --workspace --all-targets -- -D warnings`: ناجح.
  - `cargo test --workspace`: **198 ناجح، 0 فاشل** (السجل الكامل في `docs/TEST_RESULTS.md`).
  - `cargo build --release -p hyperdrive-service -p hyperdrive-desktop`: ناجح.

### 9.2 ما بقي مفتوحاً (لم يُصلح)
- ~~البنود الحرجة/العالية `#2` و`#3` و`#4` و`#5`~~ — **أُنجزت في تحديث المتابعة الثاني (القسم 10)**؛ البنود `#1`–`#8` كلها مغلقة باختبارات.
- كل بنود القسم 3 المتوسطة (بروتوكول/AUTH/PARTIAL، خادم أندرويد أحادي الخيط، JNI/ANR/UX أندرويد، `KeyHierarchy`/`Vault` بلا zeroize وبـ SHA-256 بدل HKDF، heartbeat معطّل، حدود اتصالات/توكن في control server، جسر الدرايفر يُسقط الحزم الفاشلة بدل إكمالها بخطأ، `password: None, use_dpapi:false` يسقط إلى DPAPI، `driver_bridge_active` غير معروض في `StatusReport`، مشاكل تباين/تأكيد/تجمّد واجهة سطح المكتب، `PinnedConnection` بعملية واحدة بلا reconnect، إلخ).
- معظم بنود القسم 4 المنخفضة (نقل الحزم إلى `shared/`، `.git` غير موجود، `protocol/schemas/hdp_v1_messages.json` ما زال وصفيًا/بحاجة لمراجعة، إلخ) ما عدا عزل `install.sh` وتحديث التوثيق (وحُدّث سطر حالة `protocol/specification/README.md`).
- ربط تشفير v2 في `android/jni`/`android/server`/التطبيق، وكل اختبارات جهاز أندرويد الحقيقية.
- أي بناء/تثبيت/اختبار فعلي للدرايفر أو الخدمة عبر SCM أو المثبّتات، وأي اختبار شبكة حقيقي بين جهازين، وقياسات الأداء والـ fuzzing المطوّل والمراجعة الأمنية المستقلة.

---

## 10. تحديث المتابعة الثالث (2026-12-19): هدف iSCSI المحلي وتكامل الخدمة وسطح المكتب

> هذا القسم هو «القسم 10» المشار إليه في 9.2. يضيف هدف iSCSI الجديد ويوثّق حالة الاختبارات الفعلية في 2026-12-19، مع الإبقاء على الفصل بين المُتحقق محلياً وغير المُتحقق.

### 10.1 البنود الحرجة/العالية #2–#5 (المشار إليها في 9.2)
- **#2 و#3 (بروتوكول HDP):** أُغلقت باختبارات في `protocol/hdp/tests/session.rs`: كاش التكرار المثبّت محدود بعدّ/بايتات مع ضغط `BUSY`، و`BlockWrite + BUSY/NOT_READY` لا يرفع `highest_request_id` فتُقبل إعادة المحاولة بنفس معرف الطلب (`busy_write_response_retry_is_accepted_not_rejected_as_expired`, `pinned_duplicate_cache_enforces_count_limit_and_backpressures_writes` واختبارات مرافقة).
- **#4 و#5 (تخزين v2):** أُغلقت باختبارات في `android/storage-engine/tests/store.rs`: MAC بمفتاح للـ superblocks مع fallback للنسخة الاحتياطية، checkpoints مشفّرة ومرتبطة بـ AAD، تخصيص nonce أحادي التزايد على مستوى المتجر بدفعات 65,536 تسلسلاً، واسترجاع الحد الأعلى من superblocks/checkpoints/سجلات journal. تبقى المخاطر المتبقية موثّقة (rollback للملف كامل، لا rekey، وعدم ربط v2 بتطبيق أندرويد). التفاصيل في `docs/TEST_RESULTS.md` و`docs/KNOWN_LIMITATIONS.md`.

### 10.2 هدف iSCSI الجديد (لماذا وكيف)
- **الهدف:** إظهار قرص الهاتف المقترن لويندوز كقرص SCSI عادي عبر **iSCSI Initiator المدمج في ويندوز**، دون تثبيت درايفر نواة غير موقّع، ودون test-signing، ودون تعطيل Secure Boot أو فرض التوقيع. مسار الدرايفر `HyperDriveVmd` يبقى منفصلاً وغير مُتحقق، ولا يُثبَّت درايفر اختباري على جهاز رئيسي.
- **حزمة `windows/iscsi` (`hyperdrive-iscsi`):** مكتوبة داخلياً بصفر اعتماديات خارجية و`forbid(unsafe_code)`:
  - إطار PDUs (BHS 48 بايت + AHS + data) مع digest اختياري `HeaderDigest`/`DataDigest` = `None` أو `CRC32C` (منعكس، يُرسل little-endian)؛ Login لا يُغلَّف أبداً؛ عدم تطابق header يغلق TCP، وعدم تطابق data يرسل Reject `0x02` ويعيد R2T للـ Data-Out النشط.
  - Login Phase: جلسة Normal/Discovery، انتقالات المراحل `0→1→3` و`0→3` و`1→3`، `AuthMethod=None` فقط (لا CHAP)، `MaxRecvDataSegmentLength=65536`، `MaxConnections=1`، `ErrorRecoveryLevel=0`، تفاوض `MaxBurstLength` (حتى 262144) و`FirstBurstLength` (حتى 65536) و`ImmediateData` (نعم ما لم يعرض Initiator «No») و`InitialR2T=Yes` و`MaxOutstandingR2T=1`، وأخطاء فئة 2 (`0200`..`020b`).
  - نافذة CmdSN بعرض 128 (`MaxCmdSN = ExpCmdSN + 127`)؛ أول أمر FFP غير فوري يعيد استخدام CmdSN الخاص بـ Login؛ الأوامر الفورية لا تستهلك النافذة؛ Reject/SNACK/Login-in-FFP لا تقدّم CmdSN.
  - الكتابة: بيانات فورية عند السماح + تدفق R2T/Data-Out مع TTT جديد لكل R2T وتحقق كامل من ITT/LUN/TTT/DataSN/offset/length/حدود؛ تأجيل أوامر SCSI الواردة أثناء انتظار بيانات R2T (حتى 16 MiB) وإعادة تشغيلها بالترتيب؛ ITT مكرر → Reject `0x07`.
  - SCSI: TUR، INQUIRY (vendor `HYPERDRV`، product `X Mobile Disk   `) مع VPD `0x00/0x80/0x83`، REQUEST SENSE، REPORT LUNS، READ CAPACITY(10/16)، READ/WRITE(6/10/16) مع FUA، SYNCHRONIZE CACHE(10/16)، MODE SENSE/SELECT(6/10) (بت WP عند read-only)، START STOP UNIT/PREVENT ALLOW، UNMAP (رأس 8 بايت + واصفات 16 بايت، تقسيم ≤1024 بلوك)، WRITE SAME(10/16) (UNMAP/NDOB/كتابة نمط)، VERIFY(10/16) (BYTCHK 0/1). Unit attentions: `06/29/00` عند أول Login، `06/28/00` عند الاتصال/إعادة الاتصال، `06/2A/09` عند تغيّر السعة أثناء الاتصال؛ لا UA عند الانفصال؛ INQUIRY/REPORT LUNS/REQUEST SENSE مستثناة.
  - Text/SendTargets للـ Discovery والـ Normal، وتجزئة الردود حسب MRDSL، NOP-Out/NOP-In، TMF (Abort Task/Task Set, Clear ACA/Task Set, LUN Reset, Warm/Cold Reset؛ Task Reassign/غير المدعوم → Response 5)، Logout (0/1 يغلق TCP بعد flush، 2 مع ERL=0 → Response 2، سبب غير صالح → 3)، وReject بأسباب RFC 7143 (`0x02`..`0x09`).
  - عدّادات `MetricsSnapshot` (اتصالات/جلسات، أوامر، قراءات/كتابات/bytes، flush/unmap، login/logout، أخطاء بروتوكول، آخر خطأ ووقته).
- **الخدمة (`windows/service`):**
  - حقول `ServiceConfig`: `iscsi_enabled=false`، `iscsi_bind_addr="127.0.0.1:3260"`، `iscsi_target_name="iqn.2026-01.local.hyperdrive:disk0"`، `iscsi_read_only=false`؛ تحقق من أن العنوان loopback، ولا يتعارض مع عنوان control API عندما يكون منفذه ≠ 0، وأن الـ IQN بصيغة ASCII تبدأ بـ `iqn.` وطوله 5..=223.
  - `Runtime`: بدء تلقائي عند الإقلاع إن كان مفعّلاً؛ الفشل يُسجَّل ويُعرض في `iscsi.error` ولا يُفشل إقلاع الخدمة؛ `set_iscsi(bool)` يبدأ المستمع ثم يحفظ `iscsi_enabled` (ويوقفه إن فشل الحفظ)، ويعيد المحاولة بعد فشل سابق، وidempotent عند التشغيل؛ `shutdown_iscsi()` عند الإغلاق. الخطأ يعود بـ `iSCSI target failed to start: ...`.
  - `ServiceIscsiBackend` يشارك قفل اتصال HDP مع بقية الخدمة، يقسّم الطلبات إلى `min(1024 بلوك, max_request_blocks للهاتف, 4 MiB / block_size)`, ويشتق read_only/trim_allowed من سياسة الهاتف وسياسة الخدمة، ويحوّل أخطاء الاتصال/HDP إلى `BackendError` ثم sense. كتابة متعددة القطع قد تُبقي قطعاً سابقة محفوظة إن فشلت لاحقاً (موثّق).
  - CLI: `--iscsi` و`--iscsi-bind <ADDR>` يؤثران في الذاكرة لهذه الجولة فقط ولا يُكتبان إلى `config.json`؛ الـ banner يطبع عنوان الاستماع أو الخطأ؛ الإغلاق يوقف المستمع.
  - بدون هاتف متصل: أوامر الوسائط ترجع CHECK CONDITION `02/04/02` (NOT READY)؛ عند اتصال الهاتف تُضاف UA `06/28/00`.
- **Control API (`shared/control-api`):** `ControlCommand::SetIscsi { enabled }` → `{"command":"set_iscsi","enabled":...}` والنتيجة `IscsiToggleResult { enabled }`؛ `StatusReport.iscsi: IscsiStatus { enabled, running, bind_addr, listen_addr, target_name, read_only, metrics, error }`؛ `IscsiMetrics` متوافقة مع `#[serde(default)]`.
- **سطح المكتب (`windows/desktop`):**
  - الشريط الجانبي أصبح **7 أقسام**: Dashboard، Pair & Connect، Remote Disk، Encrypted Vault، Gaming Mode، **iSCSI Target**، Logs.
  - تبويب iSCSI Target يعرض الحالة (LISTENING / NOT RUNNING / DISABLED)، زر تشغيل/إيقاف (معطّل عند انقطاع الاتصال بالخدمة أو الانشغال)، تفاصيل الهدف، العدّادات، خطوات الربط في ويندوز بصلاحيات مرتفعة، زر نسخ أوامر `iscsicli` المبنية على عنوان الاستماع وIQN الفعليين، وتحذيراً صريحاً أن Microsoft Initiator وNTFS غير مُتحققين.
  - Dashboard يعرض بطاقة iSCSI وسطور تشخيص iSCSI (ومنها في `build_diagnostics`).
- **التوثيق:** أُنشئ `docs/ISCSI_TARGET.md` (النطاق البروتوكولي، أوامر SCSI، التكامل، خطوات ويندوز، الأمان، القيود، المُتحقق وغير المُتحقق) وحُدِّثت الوثائق المرتبطة وأرقام الاختبارات.

### 10.3 التحقق الفعلي على ويندوز (2026-12-19)
- `cargo fmt --all -- --check`: ناجح.
- `cargo clippy --workspace --all-targets -- -D warnings`: ناجح.
- `cargo test --workspace`: **296 ناجحاً، 0 فاشل، 0 متجاهل** (السجل الكامل في `docs/TEST_RESULTS.md`):
  - `hyperdrive-iscsi`: **61** (45 وحدة + 16 loopback).
  - `hyperdrive-service`: **27** (14 وحدة منها 4 لـ backend iSCSI، و5 في `tests/iscsi.rs`، و7 في `tests/runtime.rs`، و1 في `tests/service.rs` غير المعدّل).
  - `hyperdrive-control-api`: **6** (منها wire format لـ `set_iscsi` وتوافق `IscsiStatus`/`IscsiMetrics`).
  - `hyperdrive-desktop`: **11**.
  - بقية الحزم: `hdp` 54، `storage` 39، `server` 5، `jni` 4، `transport` أندرويد 3، `secure-transport` 11، `hdp-io` 2، `windows-abi` 8، `translator` 8، `transport` ويندوز 11، `connection` 2، `bridge` 19، `cache` 7، `dpapi` 2، `encryption` 16.
- `cargo build --workspace --release`: ناجح؛ `hyperdrive-service.exe` (2,840,576 بايت) و`hyperdrive-desktop.exe` (7,499,776 بايت).
- Smoke للخدمة مع iSCSI (`--console --data-dir <temp> --bind-addr 127.0.0.1:0 --iscsi --iscsi-bind 127.0.0.1:0 --run-seconds 2`): خرج 0، طبع `iSCSI target listening on 127.0.0.1:<port> (target iqn.2026-01.local.hyperdrive:disk0)`، سجّل بدء المستمع وإيقافه، وبقي `iscsi_enabled=False` في `config.json` (تجاوز CLI غير محفوظ). Smoke افتراضي معطّل: خرج 0 دون سطر iSCSI وبقيت القيم الافتراضية.
- اختبارات تكامل الخدمة `tests/iscsi.rs` (5): حفظ التبديل ودورة حياة المستمع؛ فشل البدء يُبلَّغ ولا يُحفظ ثم ينجح بعد تحرير المنفذ؛ I/O كامل عبر backend الخدمة مع هاتف HDP وهمي على loopback (CRC32C، MRDSL=4096، MaxBurst=8192، FirstBurst=4096، كتابة 6 بلوكات FUA بتخطيط R2T `(4096,8192), (12288,8192), (20480,4096)`، ستة Data-In مع F كل PDU ثانية وS في الأخيرة فقط، SYNC CACHE، UNMAP 24 بايت، تحقق من مخزن الهاتف، والعدّادات)؛ NOT READY ثم UA عند الاتصال وإعادة الاتصال؛ التصدير للقراءة فقط (WP في MODE SENSE و`07/27/00` للكتابة/UNMAP). لم تُمس `dev-data/` ولا بقيت عمليات `hyperdrive*` تعمل بعد الاختبارات.

### 10.4 ما بقي غير مُتحقق أو مفتوحاً
- **غير مُتحقق (يحتاج جهازاً بصلاحيات مسؤول):** تسجيل الدخول من **Microsoft iSCSI Initiator الحقيقي** عبر `iscsicli QAddTargetPortal 127.0.0.1 3260` ثم `iscsicli QAddTarget iqn.2026-01.local.hyperdrive:disk0` ثم `iscsicli QLoginTarget ...`؛ إدارة الأقراص (`diskmgmt.msc`) وإحضار القرص Online وتهيئته GPT وإنشاء حجم NTFS وتعيين حرف محرك؛ I/O الملفات الحقيقي؛ الفصل/إعادة الاتصال أثناء تركيب NTFS؛ تسجيل الخروج (`iscsicli SessionList` ثم `iscsicli LogoutTarget <SessionId>`). لا توجد أي قياسات أداء iSCSI ولا يُقدَّم أي ادعاء سرعة.
- **قيود iSCSI المعروفة:** لا CHAP (أي عملية/مستخدم محلي يستطيع الوصول إلى `127.0.0.1:3260` أثناء التفعيل يمكنه تسجيل الدخول؛ الثقة محلية والمستمع loopback فقط، ويمكن استخدام `iscsi_read_only`)؛ تنفيذ SCSI تسلسلي لكل اتصال مع قفل اتصال HDP المشترك؛ جلسة واحدة مقصودة (`MaxConnections=1`) وبلا MPIO أو iSER أو persistent reservations أو iSCSI boot؛ لا write-back cache في الهدف؛ لا ERL>0؛ كتابة متعددة القطع قد تترك قطعاً سابقة محفوظة عند الفشل؛ Windows Initiator لم يُختبر ولا NTFS.
- **مسار الدرايفر:** كان `HyperDriveVmd` 0.3.0 بلا بناء WDK حقيقي/توقيع/تثبيت/VM وقتها. تحديث لاحق (2026-12-30): بُني `HyperDriveVmd` 0.3.1 عبر WDK `10.0.26100.0` ووُقّع بتوقيع اختباري فقط وحُمّل بعد إعادة تشغيل نظيفة عبر `oem14.inf` على VM اختباري، ونجحت اختبارات GPT/NTFS وTRIM/UNMAP وI/O بعد TRIM و`chkdsk` ونسخ متزامن مقابل محاكي الهاتف الاختباري؛ Driver Verifier وقطع الطاقة الفعلي وفصل/إلغاء/تشبع أثناء I/O وتنظيف إزالة/إعادة التثبيت والتوقيع الإنتاجي/HLK ما زالت معلّقة. لا تُثبَّت حزمة اختبارية على جهاز رئيسي ولا يُعطَّل Secure Boot. هدف iSCSI لا يحتاج هذا المسار إطلاقاً (`TEST_RESULTS.md` الأقسام 10.25-10.27).
- **بنود متوسطة/منخفضة ما زالت مفتوحة** (من 9.2 والقسم 3): فجوات HDP المتوسطة (`ClientSession` مع `HELLO` خطأ، `observe_sequence`، تحقق AUTH، `PARTIAL` يتجاوز `max_payload`، `SessionReset` في Active، `CachePolicy::Skip`، تشابه domain/exporter)، خادم التحكم بلا حد اتصالات/حد معدل للتوكن وبلا إعادة فحص `is_loopback` داخلياً، heartbeat معطّل وبلا إعادة اتصال تلقائية، `KeyHierarchy`/`Vault` بلا zeroize وبـ SHA-256 بدل HKDF، `crate windows/transport` و`windows/cache` غير موصولين بمسار الخدمة الحيّ، fallback الخزنة `password: None, use_dpapi: false`، `windows/connection` بعملية واحدة بلا pipelining، `debug` لبيانات block في control-api، أندرويد: transport أحادي الخيط/IPv4/`SystemTime`/استطلاع 20ms، JNI بلا `catch_unwind`/سباق/بلا lints، مشاكل `HyperDriveService.kt` (استدعاءات على الخيط الرئيسي، زر البدء، تدوير UUID عند المسح، `paired_at_ms`، fallback `StorageFiles`، IV/AAD في `IdentityStore`)، غياب `dataExtractionRules`/إصدار release/R8/توقيع، v2 غير موصول بأندرويد، لا اختبارات جهاز/قياسات أداء/حقن أخطاء/fuzzing مطوّل/مراجعة أمنية مستقلة.
- **أندرويد:** لا يوجد Gradle/Kotlin/Android SDK على هذا المضيف؛ تعديلات Kotlin الأخيرة غير مترجمة هنا ولا يوجد اختبار جهاز مُعاد إنتاجه هنا (المستخدم أفاد ببناء APK في Codespaces وتشغيله على هاتف حقيقي؛ لم تصل سجلات Gradle الخام).

---

## 11. تحديث المتابعة الرابع (2026-12-19): التجربة الميدانية الأولى عبر iSCSI

> هذا القسم يوثّق الأدلة التي أرسلها المستخدم (سجل الخدمة + تشخيصات Desktop) ويفصل ما تثبته الأدلة عمّا هو تقرير مستخدم وما بقي غير مُتحقق. لا يُعاد إنتاج التجربة على مضيف التطوير.

### 11.1 الأدلة الواردة

- `service.log` (الخدمة v0.1.0، وضع `--console`، مجلد البيانات `C:\Users\kabah\AppData\Local\HyperDriveX-Dev`):
  - بدء الخدمة وتوليد هوية جديدة محمية بـ DPAPI، control API على `127.0.0.1:47610`.
  - تحذيران `control authentication rejected` في 12:09:07–08 UTC قبل نجاح اتصال Desktop (رفض رمز control API وليس تسجيل دخول iSCSI).
  - اقتران `xmidleg` عبر `127.0.0.1:41443` (ADB forward)، ثم `connected to HyperDrive Mobile` بجلسة `12287393318736183931` و262,144 بلوك × 4,096 بايت = 1 GiB.
  - `iSCSI target enabled and listening on 127.0.0.1:3260 (target iqn.2026-01.local.hyperdrive:disk0)`.
- تشخيصات Desktop: `state=ACTIVE`، `read_only=false`، `trim_allowed=true`، `allocated_blocks=0` (لقطة وقت الاتصال)، `iscsi.running=true`، و`iscsi.metrics`: `active_connections=1`، `active_sessions=1`، `normal_sessions=1`، `commands=57110`، `scsi_commands=41326`، `reads=27721`، `writes=13222`، `flushes=2`، `unmaps=0`، `bytes_read=1472245760`، `bytes_written=1466130432`، `logins=3`، `logouts=2`، `rejected_logins=0`، `protocol_errors=0`؛ `vault.exists=false`، `gaming_mode=false`، `driver_bridge_configured=false`، `paired_servers=1`.

### 11.2 ما تثبته الأدلة وما أفاد به المستخدم

- **تدعمه الأدلة مباشرة:** تسجيل دخول حقيقي من Microsoft iSCSI Initiator (دورات دخول/خروج، جلسة نشطة واحدة)، 41,326 أمر SCSI، 27,721 قراءة و13,222 كتابة، عمليتا flush، ~1.47 GB قراءة و~1.47 GB كتابة، دون أي تسجيل دخول مرفوض أو خطأ بروتوكول، عبر ADB forward وبوضع console.
- **تقرير المستخدم (بلا نواتج خام مرفقة):** بناء APK عبر GitHub Codespaces وتشغيله على هاتف حقيقي؛ Disk Management/GPT/NTFS؛ تثبيت Counter-Strike 1.6 على القرص وتشغيله بترديد "106+ FPS".
- **تفسيرات:** `bytes_written` يتجاوز 1 GiB الاسمية (متوافق مع الفورمات/الكتابة فوق البيانات/إعادة التثبيت)؛ `allocated_blocks=0` قيمة bootstrap وقت الاتصال ولا تُحدَّث أثناء الاتصال؛ "106+ FPS" سلوك لعبة وليس مقياس أداء تخزين (اللعبة تعمل غالباً من RAM/GPU بعد التحميل و`fps_max` يؤثر فيه)؛ `unmaps=0` يعني أن TRIM/UNMAP لم يُثبت.

### 11.3 ما بقي غير مُتحقق

- نواتج `iscsicli SessionList` وDisk Management و`Get-Disk` و`Get-Volume` واختبار النسخ/البصمة و`Write-VolumeCache` الخام.
- TRIM/UNMAP (`Optimize-Volume -ReTrim` مع مراقبة زيادة `unmaps`)، التصدير للقراءة فقط (`iscsi_read_only`)، الفصل/`LogoutTarget` وإطفاء الهدف.
- إعادة الاتصال أثناء التركيب، Wi-Fi/USB tethering (التجربة استخدمت ADB forward فقط)، تثبيت SCM/LocalSystem، الخزنة وGaming Mode وdriver bridge (كلها `false` في التجربة)، وأي قياس throughput/IOPS/latency.
- مسار الدرايفر `HyperDriveVmd` يبقى غير مُتحقق ولا يحتاجه iSCSI.

التفاصيل المحدَّثة: [ISCSI_TARGET.md](ISCSI_TARGET.md) §9.1، [TEST_RESULTS.md](TEST_RESULTS.md) §5.1، [HOW_TO_USE.md](../HOW_TO_USE.md) أعلى الملف والقسم 10.

---

## 12. تحديث المتابعة الخامس (2026-12-19): تقوية بروتوكول HDP والجلسات وAUTH وPARTIAL

> يوثّق هذا القسم إغلاق فجوات البروتوكول المتوسطة المذكورة في القسم 3 (أ) ضمن `protocol/hdp`، مع اختبارات انحدار جديدة. لا يتضمن هذا التحديث نشر أصول جديدة على GitHub Release.

### 12.1 ما أُصلح
- **المصافحة وأخطاء `ERROR`:**
  - أُضيف `ClientEvent::HandshakeRejected { error }` ومسارات معالجة `ERROR` حسب الحالة.
  - في `HELLO_SENT`/`AUTH_PENDING`: يجب أن يطابق `request_id` معرف طلب HELLO؛ الخطأ أو عدم التطابق يفشل الجلسة (`ZeroRequestId`/`UnexpectedRequestId`)، والصحيح يُبثّ `HandshakeRejected` ثم `Failed`.
  - في `OPEN_SENT`: خطأ بمعرف `AUTH_RESPONSE` → `AuthFailed`، وبمعرف `SESSION_OPEN` → `OpenRejected`، وغير ذلك → `UnexpectedRequestId`.
  - `windows/translator` يحوّل `HandshakeRejected` إلى `SessionUnavailable`.
- **`AUTH_CHALLENGE` ومعرّفات الطلب:** يجب أن يساوي `request_id` معرف HELLO؛ وفي `OPEN_SENT` تُعاد استجابة `AUTH_RESPONSE` ثم `SESSION_OPEN` المخزّنتان بنفس المعرفات/الحمولات مع `REQUEST | RETRANSMIT` وتسلسل جديد؛ التحدي المتغيّر → `PayloadMismatch`.
- **AUTH:** بتات `AUTH_FEATURE_MASK` مرفوضة في `ClientConfig.features`/`ServerConfig.server_features` (`InvalidConfiguration`) ولا تأتي إلا من `with_auth`؛ الخادم يرفض HELLO الذي لا يحمل بت الطريقة المفعّلة بـ `ERROR UNAUTHENTICATED` واحد (معرف HELLO) ويفشل، وكذلك `AUTH_RESPONSE`. domain النص method 2 أصبح `HDX-HDP-AUTH-TLS-EXPORTER-TRANSCRIPT-V1` (منفصلاً عن label الـexporter `HDX-HDP-AUTH-TLS-EXPORTER-V1`) مع اختبار وحدة للفصل.
- **`observe_sequence` و`session_id` والحالة النهائية:** التحقق من `session_id` المتوقع أصبح قبل فحص التسلسل؛ `sequence == 0` أو الطفح (`u64::MAX`) يفشل الجلسة وينظّف الطلبات المعلّقة؛ الجلسات الطرفية (`CLOSED`/`FAILED`) ترفض كل الإطارات؛ `fail()` يمسح الطلبات والمعرفات والـfragments.
- **`PARTIAL` وحد الحمولة:** الحد المتفاوض عليه يحكم كل إطار والحمولة المنطقية بعد إعادة التجميع معاً؛ `validate_logical_payload` في العميل والخادم يرفض تجاوزه بـ `LimitExceeded { field: "logical payload" }`؛ `next_frames` في الخادم يعيد إطاراً واحداً فقط ويرفض استجابة تتجاوز الحد مع إبقاء الطلب المعلّق؛ لا يمكن للمرسل تجاوز الحد بتقسيم حمولة كبيرة إلى إطارات صغيرة.
- **الخادم:** `SESSION_RESET` يُقبل فقط في `SUSPENDED` ويرفض في `ACTIVE` بـ `InvalidState`؛ `respond_error` يستخدم `is_transient_error(code)` فيختار `CachePolicy::Skip` ويسجّل `remember_retryable_write` للكتابات، فتُنفَّذ إعادة المحاولة بدل إرجاع خطأ مخزّن؛ فحص `is_response()` يقع بعد Hello/AuthResponse/SessionOpen وقبل `Disconnect`/`Error` فيرفض الإطارات ذات اتجاه response بـ `UnexpectedMessage`.

### 12.2 الاختبارات والتحقق (2026-12-19)
- `cargo fmt --all -- --check`: ناجح.
- `cargo clippy --workspace --all-targets -- -D warnings`: ناجح.
- `cargo test --workspace`: **313 ناجحاً، 0 فاشل، 0 متجاهل**:
  - `hdp`: **71** (وحدة 7، `malformed` 8، `protocol` 7، `session` **48**، `vectors` 1) — منها 15 اختبار تكامل جديد في `protocol/hdp/tests/session.rs` (أخطاء المصافحة، معرف الطلب الخاطئ، رفض بتات AUTH في الإعدادات، تسلسل صفري/طافح وتنظيف المعلّق، `session_id` قبل التسلسل، الجلسات الطرفية، تجميع طلب/استجابة 600 بايت بحد 540، `SESSION_RESET` في `ACTIVE`، الأخطاء العابرة وإعادة تنفيذ القراءة/الكتابة، رفض `DISCONNECT`/`ERROR` باتجاه response).
  - بقية الحزم بلا تغيير في أعدادها: `iscsi` 61، `service` 27، `storage` 39، `bridge` 19، `encryption` 16، `transport` ويندوز 11، `desktop` 11، `secure-transport` 11، `translator` 8، `windows-abi` 8، `cache` 7، `control-api` 6، `server` 5، `jni` 4، `transport` أندرويد 3، `connection` 2، `dpapi` 2، `hdp-io` 2.
- `cargo build --workspace --release`: ناجح؛ `hyperdrive-service.exe` = 2,845,184 بايت (SHA-256 `80131AF913884F137AC6D47AE9D75CFE89056D482167E4CB8940F313043C8B20`)، `hyperdrive-desktop.exe` = 7,499,776 بايت (غير متغيّر، SHA-256 `1155BA90674760AA50730CDABA6CFDFB3A039889B82F4538FA2263998BC7F015`). لم يُنشر أي أصل جديد.
- **ملاحظة الإصدار المنشور:** `v0.1.0-test.1` (id `489124813`، prerelease) يبقى بناءً قديماً (tag `e5734c9`) ولا يحتوي هذه التغييرات؛ الملفان أعلاه محليان فقط وغير موقّعين.

### 12.3 ما بقي مفتوحاً
- ~~نظافة الأسرار وHKDF/zeroize: `AuthKey`، `DeviceIdentity::to_bundle()`/`from_der`/`private_key`، `PairingRequest` (token في `Debug`)، `RemoteReadResult`/`VaultReadResult`، `KeyHierarchy`/`Vault` (`ZeroizeOnDrop` وHKDF بدل SHA-256).~~ — **نُقلت إلى القسم 13 وأُغلقت في 2026-12-20.**
- ~~فجوات `shared/secure-transport` الأربع المذكورة في القسم 3 (أ) (تحقق تطابق المفتاح بالشهادة، حد لكل IP، احتساب الطلبات المشوّهة/`SelfPairing`، إخفاء حقول `PairingOffer`).~~ — **نُقلت إلى القسم 13 وأُغلقت في 2026-12-20.**
- بقية عناصر القسم 3 (أندرويد/ويندوز) ومراجعة AUTH/pairing المستقلة واختبارات الجهاز وfuzzing المطوّل.

---

## 13. تحديث المتابعة السادس (2026-12-20): نظافة الأسرار، HKDF-SHA256، وتحقق النقل الآمن

> يُغلق هذا القسم البنود الأمنية التي نُقلت من 12.3 (ومن القسم 3) مع اختبارات انحدار. لا يتضمن نشر أصول جديدة على GitHub Release: الثنائيات المبنية محلياً غير موقّعة وغير منشورة.

### 13.1 ما أُصلح
- **نظافة أسرار AUTH في `protocol/hdp`:**
  - `AuthKey` و`ClientAuth` و`ServerAuth` تطبّق `Zeroize` و`ZeroizeOnDrop` (والأخير `Drop` يصفّر المفتاح والتحدي)؛ أُزيل `Copy` عن `ClientAuth`/`ServerAuth`.
  - محرّكا العميل والخادم يقترضان مفاتيح AUTH المُهيّأة (`as_ref()`) بدل نقلها لبناء النص/الإثبات؛ لا تغيير على تنسيق الإطارات السلكية.
  - `protocol/hdp` أضاف اعتماد `zeroize = "1.9"` الموجود أصلاً في مساحة العمل/القفل.
- **HKDF-SHA256 وتصفير مفاتيح الخزنة في `windows/encryption`:**
  - `derive_data_key` تستخدم RFC 5869 HKDF-SHA256 مبنيّاً على `hmac 0.12` + `sha2 0.10` (بلا مكتبة خارجية جديدة): extract بملح ثابت `HDX-DATA-KEY-SALT-V1`، ثم expand بمعلومات `HDX-DATA-KEY-V1 || epoch_le`؛ القيم الوسيطة في `Zeroizing`.
  - `KeyHierarchy` و`Vault` تطبّق `Zeroize` و`Drop` و`ZeroizeOnDrop` (تصفير `wrapping_key` وكل مفاتيح الحقب و`vault_id`)؛ `Debug` يخفي المادة المفتاحية (`REDACTED`)، ومتغيرات مؤقتة في `from_password`/`insert_epoch` مغلّفة بـ`Zeroizing`.
  - **تنبيه سلوكي:** هذا يغيّر مفاتيح الحقب المشتقة مقارنة ببناء `Sha256(wrapping_key || epoch_le)` السابق. `KeyHierarchy`/`Vault` مساعدات in-memory/legacy لا تحفظ اشتقاقاً دائماً، فلا يوجد توافق اشتقاق محفوظ مطلوب؛ متحكّم `migration` غير مستخدم في الخزنة الحية.
- **`shared/secure-transport` — الهوية والاقتران:**
  - `DeviceIdentity::to_bundle() -> Zeroizing<Vec<u8>>`؛ `from_bundle` يلفّ المفتاح الخاص المستخرج بـ`Zeroizing`؛ `from_der`/`from_der_parts` يحلّلان المفتاح من عرض DER مستعار بلا نسخة إضافية، ويتحققان من الشهادة والمفتاح عبر `CertifiedKey::keys_match` (شهادة غير صالحة → `InvalidCertificate`، عدم تطابق/مفتاح غير معروف → `InvalidPrivateKey`). نسخة `private_key()` المملوكة (يتطلبها rustls) موثّقة بأن مزوّد ring يلفّها بـ`Zeroizing` قبل التحليل.
  - `PairingOffer` و`PairingRequest` بحقول خاصة مع accessors (`endpoint()`, `server_fingerprint()`, `token()`, `expires_at_ms()`, `protocol_version()`) وتوكن داخل `Zeroizing`؛ `Debug` لكليهما يطبع `token: "<redacted>"`.
  - `PairingServer` يتتبع الفشل لكل IP عبر `accept(peer_ip, token, peer_fingerprint, now_ms)` و`record_rejected_request(peer_ip, now_ms, &error)`: خمس محاولات فاشلة من عنوان واحد خلال 30 ثانية تحجب ذلك العنوان (`TooManyAttempts`) دون استهلاك العرض؛ كل عنوان مميز يُحتسب مرة واحدة فقط في الحد العام (5 عناوين مختلفة تُبطل العرض) عبر `counted_global`؛ انتهاء النافذة يصفّر فشل العنوان دون السماح له بالاحتساب العالمي مرتين؛ يُتتبع حتى 64 عنواناً (تُقلَّم المنتهية/يُطرد الأقدم). الطلبات المشوّهة/غير المدعومة/`SelfPairing` تُحتسب وتُعاد لها `InvalidToken` (أو `UnsupportedVersion`) بدل `NoActiveOffer`، و`accept_pairing_connection` في `tls.rs` يستخرج عنوان الند من `TcpStream` ويمرّره للمحدّد.
  - الملفات المتأثرة في المستدعين: `android/jni/src/transport.rs` (مساعد JNI عام `AsRef<[u8]>` يقبل `Zeroizing`)، `android/transport`, `windows/connection`, `windows/service` واختباراتها.
- **`shared/control-api`:** `RemoteReadResult` و`VaultReadResult` لهما `Debug` مخصص يطبع `data: "<redacted>"` مع إبقاء الحقول الوصفية.

### 13.2 الاختبارات والتحقق (2026-12-20)
- `cargo fmt --all -- --check`: ناجح.
- `cargo clippy --workspace --all-targets -- -D warnings`: ناجح.
- `cargo test --workspace`: **324 ناجحاً، 0 فاشل، 0 متجاهل** (31 ثنائي اختبار غير فارغ، 43 استدعاء harness مع أهداف الوحدة الفارغة، 18 مجموعة doc-test بصفر اختبارات doc):
  - `hdp`: **72** (وحدة 8، `malformed` 8، `protocol` 7، `session` 48، `vectors` 1) — اختبار جديد `auth_types_zeroize_on_drop`.
  - `windows/encryption`: **20** (وحدة 4، `encryption` 12، `migration` 4) — اختبارات RFC 5869 Case 1 (PRK `07770936…2b3e5` وOKM `3cb25f25…b887185865`)، `derive_data_key` للعصرين 1/2، `secret_types_zeroize_on_drop`، وإخفاء `Debug`.
  - `shared/control-api`: **7** (وحدة) — اختبار إخفاء بيانات `RemoteReadResult`/`VaultReadResult`.
  - `shared/secure-transport`: **16** (`transport`, صافي +5) — رفض عدم تطابق مفتاح/شهادة الهوية، accessors وإخفاء `Debug` للاقتران، حد لكل IP/عرض لمرة واحدة/استعادة بعد النافذة، وطلبات مشوّهة/إصدار غير مدعوم عبر TLS.
  - بقية الحزم بلا تغيير: `iscsi` 61، `service` 27، `storage` 39، `bridge` 19، `transport` ويندوز 11، `desktop` 11، `translator` 8، `windows-abi` 8، `cache` 7، `server` 5، `jni` 4، `transport` أندرويد 3، `connection` 2، `dpapi` 2، `hdp-io` 2.
- `cargo build --workspace --release`: ناجح (2026-12-20 14:00 بالتوقيت المحلي):
  - `hyperdrive-service.exe` = 2,847,232 بايت، SHA-256 `07CAE38550BF50DC43CC71EB77A606B0854B541732D2560E91AEDAA5C747AA03`.
  - `hyperdrive-desktop.exe` = 7,499,776 بايت، SHA-256 `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`.
- **اختبارات الدخان:** لم تُعَد على هذين الثنائيين الجديدين؛ آخر اختبارات دخان (console/iSCSI/desktop) استخدمت بناء الخدمة الأقدم 2,840,576 بايت.
- **الإصدار المنشور:** `v0.1.0-test.1` (id `489124813`، prerelease، tag `e5734c9`) أقدم من كل هذه التغييرات؛ الثنائيات أعلاه محلية فقط وغير موقّعة.

### 13.3 ما بقي مفتوحاً
- مراجعة أمنية مستقلة لنص/تصميم HDP AUTH وتصميم الاقتران/TLS وهوية الشهادة؛ ما زالت KDFs المخصصة لـnonces/key-verifier في format v2 (SHA-256 نطاقي) بحاجة مراجعة (HKDF أُضيف فقط لاشتقاق مفاتيح الحقب في `windows/encryption`).
- دلالات الحد لكل IP مقصودة ومحدودة: خمسة عناوين مختلفة يمكنها إبطال العرض (5 محاولات لكل عنوان)، والحدّ يتتبع 64 عنواناً فقط لكل عرض؛ الحجب يخص نافذة 30 ثانية ولا يمنع هجوماً موزّعاً بعناوين متعددة.
- `zeroize` يقلل بقاء الأسرار في الذاكرة لكنه ليس ضماناً ضد نسخ/تسريب الذاكرة أو سلوكيات المُصرّف (مثل نسخ داخل rustls)؛ نسخة `DeviceIdentity::private_key()` المملوكة تعتمد على تصفير مزوّد ring.
- بقية بنود الأمان/المنتج: heartbeats/reconnect و`SESSION_RESET` تلقائي؛ حدود اتصالات/معدّل توكن في control server وإعادة فحص `is_loopback` داخلياً؛ فجوات أندرويد (transport أحادي الخيط/IPv4/`SystemTime`، JNI `catch_unwind`/سباقات/لينتات، دورة حياة/زر البدء/`eraseStore`/`PairingStore`/`dataExtractionRules`/release-R8)؛ ربط v2 بتطبيق أندرويد؛ عزل `KeyHierarchy`/`Vault` كـlegacy أو دمج rekey؛ اختبارات جهاز/SCM/WDK/VM؛ fuzzing مطوّل؛ وقياسات أداء حقيقية.

---

## 14. تحديث المتابعة السابع (2026-12-20): نبضات HDP وإعادة الاتصال التلقائية بـ`SESSION_RESET`

> يُغلق هذا القسم بند النبضات/إعادة الاتصال المذكور في 13.3 مع اختبارات loopback. لا يتضمن نشر أصول جديدة على GitHub Release: الثنائيات المبنية محلياً غير موقّعة وغير منشورة. اختبارات إعادة الاتصال الفعلية على هاتف/شبكة حقيقية أو جهاز فعلي لم تُجرَ هنا.

### 14.1 ما أُصلح
- **`windows/connection`:**
  - `PinnedConnection` يملك `TlsClient` ونقطة النهاية وبصمة الخادم المثبّتة، ويحتفظ بحالة الجلسة ومؤقّتات منطقية؛ أُضيف `MaintenanceOutcome { Active, Suspended, Terminal }` و`maintain()` (إرسال النبضات عند الاستحقاق وقراءة إطار واحد بمهلة 5ms) و`ensure_ready()` و`reconnect_reset()`.
  - عند فقد النقل أو انتهاء مهلة النبضة تصبح الجلسة `SUSPENDED` مع إسقاط التدفق القديم؛ إعادة الاتصال تفتح TCP جديداً مع TLS 1.3 مثبّت، ثم ترسل `SESSION_RESET` وتعيد bootstrap (`DEVICE_INFO` + `GET_CAPACITY`) قبل السماح بأي I/O جديد، وتحافظ على نفس `session_id`.
  - العملية التي كانت جارية عند فشل النقل تفشل وتُبلَّغ بصدق دون إعادة توصيل وإعادة إرسال خفية (قد تكون كتابة غير مؤكدة)؛ تبقى الجلسة قابلة للاستئناف في العملية التالية. رفض `SESSION_RESET` يُبلَّغ كـ`ConnectionError::ResetRejected(status)` وحالة نهائية.
  - مفتاح AUTH المشتق من TLS exporter يُخزَّن في `Zeroizing<[u8; 32]>`؛ لا يُعاد AUTH عند `SESSION_RESET` (يعتمد على TLS المتبادل المثبّت) بل عند فتح جلسة `HELLO` جديدة فقط.
- **`windows/service`:**
  - `Runtime::connect` يستخدم `Timeouts::default()` (نبضة 2000ms/مهلة 10000ms). حلقة الخدمة/الكونسول تستدعي `maintain_connection()` كل دورة؛ تستخدم `try_lock` فلا تتعطل إذا كانت عملية I/O جارية، وتسجّل التعليق مرة واحدة والاستعادة مرة واحدة. التعليق يُبقي الاتصال مسجّلاً؛ الفشل النهائي يُسجَّل ويُسقط الاتصال.
  - `status`/`connection_summary`/`bridge_geometry`/`driver_config` تتطلب `ACTIVE` مع `ready_info` متاحاً (تُعيد `None` أثناء التعليق)؛ مسارات `remote_*` و`driver_bridge` و`iscsi` تستدعي `ensure_ready()` كسولاً وتُسقط الاتصال عند الحالة النهائية. رفض إعادة الضبط يُربَط بـ`ServiceError::NotConnected`/`BackendError::NotConnected` (جدول iscsi أصبح 15 حالة).
- **`android/transport`:**
  - توزيع أول إطار على ارتباط TLS جديد: `HELLO` جديد يبدأ جلسة `ServerHost` جديدة ويزيد `total_sessions`؛ `SESSION_RESET` يُقبل فقط إذا كانت جلسة الخادم الحالية `SUSPENDED` ومطابقة لـ`session_id` في الإطار، فيستأنف نفس الجلسة المنطقية دون معرّف جديد أو زيادة `total_sessions` أو تحدٍّ AUTH جديد. إعادة ضبط شاردة/غير مطابقة تُرفض ويُغلق الارتباط.
  - AUTH يُجرى فقط عند فتح جلسة جديدة (بعد `HELLO`) وليس عند `SESSION_RESET`؛ استئناف الارتباط يعتمد على شهادة العميل المثبّتة في TLS المتبادل.

### 14.2 الاختبارات والتحقق (2026-12-20)
- `cargo fmt --all -- --check`: ناجح.
- `cargo clippy --workspace --all-targets -- -D warnings`: ناجح.
- `cargo test --workspace`: **330 ناجحاً، 0 فاشل، 0 متجاهل** (31 ثنائي اختبار غير فارغ، 43 استدعاء harness، 18 مجموعة doc-test بصفر اختبارات doc):
  - `windows/connection`: **5** (صافي +3) — AUTH/قراءة/كتابة/FUA/flush/unmap وإعادة اتصال، رفض بصمة خادم خاطئة، كشف مهلة النبضة عبر `maintain()` والاستئناف بـ`SESSION_RESET`، فشل عملية جارية بصدق ثم إعادة اتصال القراءة التالية، ورفض `SESSION_RESET` النهائي.
  - `windows/service`: **28** (وحدة 14 + iscsi 5 + runtime 8 + legacy 1) — اختبار تكامل جديد يوجّه الخدمة عبر `TcpProxy` محلي قابل للقطع: كتابة/flush/قراءة ثم قطع البروكسي، تدوير `maintain_connection()` حتى التعليق (`connection`/`bridge_geometry`/`driver_config` كلها `None`)، ثم `remote_read` يعيد الاتصال كسولاً ويحافظ على `session_id` والبيانات مع بقاء `total_sessions == 1`، وقطع ثانٍ يتحقق من مسار إعادة الاتصال عبر `execute_driver_packet`.
  - `android/transport`: **5** (صافي +2) — استئناف جلسة معلّقة بـ`SESSION_RESET` دون `session_id` جديد، ورفض reset شارد.
- `cargo build --workspace --release`: ناجح؛ `hyperdrive-service.exe` = 2,874,880 بايت، SHA-256 `51ED04AC5B94F7852E14989176209DF7575C91207DDBD9F6A03B5CE5E0071F16`؛ `hyperdrive-desktop.exe` = 7,499,776 بايت، SHA-256 `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130` (لم يُعَد بناؤه في هذه الدفعة).
- **اختبارات الدخان:** لم تُعَد على الثنائي الجديد؛ آخر اختبارات دخان (console/iSCSI/desktop) استخدمت بناء الخدمة الأقدم 2,840,576 بايت.

### 14.3 ما بقي مفتوحاً
- إعادة الاتصال كسولة (عند العملية/الصيانة التالية) وليست dialer خلفياً؛ ما زال هناك عملية واحدة in-flight بلا pipelining.
- كلفة استطلاع الصيانة (قراءة بمهلة 5ms لكل دورة خدمة) غير مقاسة على المدى الطويل.
- اختبارات إعادة الاتصال كلها loopback على المضيف؛ لم تُختبر إعادة اتصال فعلية على هاتف/شبكة حقيقية أو انقطاع Wi-Fi/USB أثناء تركيب NTFS.
- إذا أُعيد تشغيل عملية أندرويد وفُقدت الجلسة المعلّقة، فإن `SESSION_RESET` من عميل Windows سيُرفض (نهائي) بدل إنشاء جلسة جديدة تلقائياً؛ يلزم إعادة اتصال يدوية/جديدة.
- لا يزال تصميم AUTH/pairing بلا مراجعة أمنية مستقلة، وتبقى بنود 13.3 الأخرى (حدود control server، فجوات أندرويد، v2 في أندرويد، عزل `KeyHierarchy`/`Vault`، CI، اختبارات جهاز/WDK/VM، fuzzing، القياسات) مفتوحة. أُغلقت حدود control server في القسم 15 أدناه، وتبقى مصادقة لكل مستخدم وحماية التوكن الصحيح المسرّب مفتوحة.

---

## 15. تحديث المتابعة الثامن (2026-12-20): تقوية `ControlServer` (رفض non-loopback، حد الاتصالات، وتحديد التوكنات الخاطئة)

> يُغلق هذا القسم بند حدود control server وإعادة فحص `is_loopback` المذكور في 13.2/13.3، دون تغيير توقيع `ControlServer::start(runtime, addr, stop)`. الثنائيات المبنية محلياً غير موقّعة وغير منشورة، ولم تُعَد اختبارات الدخان على الثنائي الجديد. كل الاختبارات الجديدة loopback على هذا المضيف، ولا تُثبت سلوكاً حقيقياً متعدد المستخدمين أو عبر جلسة Desktop/خدمة مثبتة.

### 15.1 ما أُصلح
- **`windows/service/src/control_server.rs`:**
  - أُضيف `ControlServerConfig` عام مع `Default` و`DEFAULT_MAX_CONTROL_CONNECTIONS = 16`، `DEFAULT_AUTH_FAILURE_LIMIT = 5`، `DEFAULT_GLOBAL_AUTH_FAILURE_LIMIT = 32`، `DEFAULT_AUTH_FAILURE_WINDOW = 60s`، و`DEFAULT_MAX_TRACKED_AUTH_PEERS = 64`، وتُصدَّر من `hyperdrive_service` في `lib.rs`.
  - `ControlServer::start` يحتفظ بتوقيعه ويستدعي `start_with_config(..., ControlServerConfig::default())`؛ التحقق من القيم الصفرية (الاتصالات/الحد لكل IP/العام/النافذة/عدد المتتبع) يفشل بـ`ServiceError::Config` قبل أي bind أو spawn.
  - `validate_bind_addr` داخل `start_with_config` يرفض أي عنوان غير loopback (`addr.ip().is_loopback()`) بـ`ServiceError::Config` قبل bind الخادم، وليس فقط عبر تحقق `ServiceConfig`.
  - `ConnectionPermit` بـRAII وعدّاد ذري (CAS) يفرض سقف الاتصالات المتزامنة/خيوط المعالجة؛ يُنقل التصريح إلى closure المعالج فيُحرَّر عند كل مسار خروج بما فيه فشل spawn. الاتصال الزائد عند التشبع يستقبل `AuthResponse { ok: false, error: Some("control server busy: too many concurrent connections") }` مع مهلة كتابة 100ms ثم يُغلق.
  - `AuthRateLimiter` يحتفظ في `Mutex` (مع استعادة عند السم) بخريطة نوافذ ثابتة لكل IP (`HashMap<IpAddr, FailureWindow>`) ونافذة عامة؛ النوافذ المنتهية تُقلَّم ويُستبعد الأقدم عند بلوغ `max_tracked_auth_peers`؛ تجاوز ميزانية IP أو العام يُعيد `RateLimited` دون تمديد النافذة. الافتراضات: 5 إخفاقات لكل IP و32 عاماً لكل 60 ثانية، بحد أقصى 64 IP متتبع.
  - التوكن الصحيح يُفحَص أولاً ويُقبل دائماً ولا يمس نوافذ الإخفاق؛ التوكن الخاطئ ضمن الميزانية يُسجَّل ويُرد بـ`"invalid control token"`، والمحدود يُرد بـ`"too many failed authentication attempts; retry later"` دون تسجيل تحذير لكل محاولة. JSON مصادقة مشوّه لا يُحسب كإخفاق توكن.
- **`windows/service/tests/runtime.rs`:** أُضيفت مساعدات `ServiceHarness::start_with_control_config` و`AuthRequest`/`AuthResponse` عبر JSON، وثلاثة اختبارات تكامل: رفض non-loopback عبر `ControlServer::start`، تشبع سقف اتصالين ورد busy ثم تحرير المقعد بعد إغلاق عميل خامل، وتحديد التوكنات الخاطئة مع قبول التوكن الصحيح واستعادة الميزانية بعد نافذة قصيرة.
- **اختبارات الوحدة الخمسة الجديدة في `control_server.rs`:** `validate_bind_addr_accepts_only_loopback`، `config_validation_rejects_zero_limits`، `peer_failures_are_rate_limited_and_recover_after_window`، `global_failure_limit_is_shared_across_peers_and_recovers`، و`tracked_peers_are_bounded_and_expired_entries_pruned`.

### 15.2 الاختبارات والتحقق (2026-12-20)
- `cargo fmt --all -- --check`: ناجح.
- `cargo clippy --workspace --all-targets -- -D warnings`: ناجح.
- `cargo test --workspace`: **338 ناجحاً، 0 فاشل، 0 متجاهل** (31 ثنائي اختبار غير فارغ، 43 استدعاء harness مع أهداف الوحدة الفارغة، 18 مجموعة doc-test بصفر اختبارات doc):
  - `windows/service`: **36** (صافي +8) — وحدة 19 (منها 5 control-server جديدة)، `iscsi` 5، runtime 11 (منها 3 جديدة)، legacy 1.
  - بقية الحزم بلا تغيير: `hdp` 72، `storage` 39، `bridge` 19، `encryption` 20، `secure-transport` 16، `transport` ويندوز 11، `desktop` 11، `iscsi` 61، `translator` 8، `windows-abi` 8، `control-api` 7، `cache` 7، `windows/connection` 5، `server` 5، `android/transport` 5، `jni` 4، `dpapi` 2، `hdp-io` 2.
- `cargo build --workspace --release`: ناجح؛ `hyperdrive-service.exe` = 2,895,872 بايت، SHA-256 `CBE8DB54F427DB6FA5980306F0B3FCE9D9CBEE560591B18ADFB8BEAB57E3C2FE`؛ `hyperdrive-desktop.exe` دون تغيير 7,499,776 بايت، SHA-256 `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130` (لم يُعَد بناؤه في هذه الدفعة).
- **اختبارات الدخان:** لم تُعَد على الثنائي الجديد؛ آخر اختبارات دخان (console/iSCSI/desktop) استخدمت بناء الخدمة الأقدم 2,840,576 بايت.

### 15.3 ما بقي مفتوحاً
- **لا مصادقة لكل مستخدم:** أي مستخدم محلي يقرأ `control.token` يستطيع إرسال الأوامر؛ الحدود الجديدة لا تحلّ ACL/التفويض متعدد المستخدمين.
- **التوكن الصحيح يتجاوز المحدد:** المحاولات الصحيحة لا تُحدَّد ولا تُعيد ضبط النافذة، لذا توكن مسرّب/مقروء محلياً يظل فعّالاً؛ الحالة in-memory وتُصفَّر عند إعادة تشغيل الخدمة.
- **العناوين المحلية تشترك في `127.0.0.1`:** حدّ «لكل IP» فعلياً حدّ لكل مضيف في نشر loopback؛ رفض التشبع/المعدل مُختبر بعملاء TCP محليين فقط، وليس مع Desktop حقيقي أو خدمة SCM أو عدة مستخدمين.
- ما زالت بنود 13.3/14.3 الأخرى مفتوحة: فجوات أندرويد (transport أحادي الخيط/IPv4/`SystemTime`، JNI `catch_unwind`/سباقات/لينتات، دورة حياة/زر البدء/`eraseStore`/`PairingStore`/`dataExtractionRules`/release-R8)، ربط v2 بتطبيق أندرويد، عزل `KeyHierarchy`/`Vault` أو rekey، CI، اختبارات جهاز/SCM/WDK/VM، fuzzing مطوّل، والقياسات الحقيقية، والمراجعة الأمنية المستقلة.

---

## 16. تحديث المتابعة التاسع (2026-12-20): تقوية نقل أندرويد وحدود JNI

> يُغلق هذا القسم بنود نقل أندرويد وحدود JNI المذكورة في 13.3/14.3/15.3 (التسلسل الأحادي، IPv4 فقط، `SystemTime`، غياب `catch_unwind`/معالجة السباق/اللينتات). لا يتضمن نشر أصول جديدة على GitHub Release: الثنائيات المبنية محلياً غير موقّعة وغير منشورة. كل الاختبارات الجديدة loopback على المضيف أو اختبارات وحدة Rust؛ لم يُبنَ NDK `.so` أو APK هنا، ولم تُستدعَ صادرات JNI الـ34 عبر JVM حقيقي أو جهاز.

### 16.1 ما أُصلح
- **`shared/secure-transport`:** فصل دالة الاقتران إلى `read_pairing_request` و`evaluate_pairing_request` و`write_pairing_response` مع `PairingRequestRead`، وإضافة `TlsServer::accept_cancellable` و`read_pairing_request_cancellable` (استطلاع `should_stop` كل 100ms مع مهلة إجمالية 10s وإرجاع `Interrupted` عند الإلغاء)؛ أُبقيت `accept_pairing_connection` و`read_pairing_request` بسلوكها السابق.
- **`android/transport`:**
  - خيوط قبول متعددة + عامل bounded لكل اتصال بسقف `MAX_CONCURRENT_CONNECTIONS = 16`؛ سجل اتصالات يتتبع نسخ `TcpStream` ومقابض العمال، حراسة RAII للمقاعد، وتنظيف العمال المنتهين.
  - ربط wildcard مزدوج المكدس: يفضّل IPv6 (`[::]`) ثم IPv4 على المنفذ نفسه عند توفره، وإلا يرجع إلى IPv4 (`0.0.0.0`)؛ الإيقاف يوقظ المستقبلات عبر اتصال loopback ذاتي ثم يغلق التدفقات ويجمع الخيوط.
  - `OfferClock` يحوّل الزمن الأحادي `Instant` إلى حقبة العرض المقدمة من المستدعي (`now_ms`) لانتهاء العروض ونوافذ الفشل و`paired_at_ms`، وطوابع `ServerHost` تستخدم الزمن الأحادي المنقضي منذ `started_at`؛ تغيّر ساعة الحائط لا يمدّد/يقصّر العروض.
  - قراءة طلب الاقتران تتم خارج قفل حالة الاقتران؛ قراءة TLS/الاقتران قابلة للإلغاء؛ `session_gate` يبقي جلسة HDP نشطة واحدة فقط.
  - أُبقيت دلالات الإطار الأول: `HELLO` جديد يبدأ جلسة `ServerHost` جديدة ويزيد `total_sessions`، و`SESSION_RESET` يُقبل فقط لجلسة `SUSPENDED` مطابقة فيستأنفها دون جلسة/معرّف جديد أو AUTH جديد؛ AUTH يُجرى عند فتح جلسة جديدة فقط، وإعادة الضبط الشاردة تُرفض.
- **`android/jni`:**
  - `HostEntry { host, lifecycle }` و`HostLifecycle { closed }`؛ `with_host` وبدء النقل يفحصان `closed` تحت قفل دورة الحياة؛ `nativeCloseServer` يزيل المضيف من السجل ثم يعلّم الإغلاق ويزيل نقلاته المطابقة ذرّياً تحت قفل دورة الحياة، ثم يغلق النقلات خارج القفل؛ بدء النقل يحتفظ بقفل دورة الحياة عبر البدء والإدراج ويرفض المضيف المغلق.
  - `guard_jni`/`catch_panic`/`panic_payload_message` يغلّف كل نقاط دخول `extern "system"` الـ34 (17 جذرية + 17 نقل)؛ أي panic يتحول إلى `java/lang/IllegalStateException` برسالة `native panic: ...` مع إرجاع افتراضي آمن. أُبقيت السلوكيات العامة لـ`NativeOpenConfig`/`NativeError`/`NativeHost`.
  - `android/jni/Cargo.toml` يعكس لينتات مساحة العمل مع `unsafe_code = "deny"` بدل `forbid` و`#[allow(unsafe_code)]` على أغلفة JNI الـ34 فقط؛ rustc 1.97.1 يرفض `#[no_mangle]` (وحتى `#[unsafe(no_mangle)]`) تحت `forbid(unsafe_code)` (تحقق باختبار مصغّر)، و`clippy` يمر.
- **`android/transport/tests/transport.rs` و`android/jni/src/tests.rs`:** اختبارات تكامل/وحدة جديدة (أدناه). `vs/` بقي غير متتبع ولم يُلمس.

### 16.2 الاختبارات والتحقق (2026-12-20)
- `cargo fmt --all -- --check`: ناجح.
- `cargo clippy --workspace --all-targets -- -D warnings`: ناجح.
- `cargo test --workspace`: **348 ناجحاً، 0 فاشل، 0 متجاهل** (43 استدعاء harness: 34 ثنائي اختبار غير فارغ + 9 أهداف وحدة/اختبار فارغة، و18 مجموعة doc-test بصفر اختبارات doc؛ السجل في `$env:TEMP\opencode\test-workspace.log` بحجم 68,384 بايت و61 سطر نتيجة):
  - `android/transport`: **13** (وحدة 3 + `transport` loopback 10؛ صافي +8) — اختبارات الوحدة: `offer_clock_maps_monotonic_elapsed_to_offer_epoch`، `offer_clock_expires_pairing_offer_by_monotonic_elapsed`، `wake_addr_targets_loopback_for_unspecified_bind_addresses`؛ اختبارات loopback الخمسة الجديدة: `stalled_tls_handshake_does_not_block_pairing_or_shutdown`، `stalled_pairing_request_does_not_block_concurrent_pairing`، `active_hdp_session_does_not_block_another_client_pairing`، `unspecified_bind_serves_ipv4_and_ipv6_pairing`، `connection_cap_rejects_cleanly_and_recovers_after_stalled_clients_close`.
  - `android/jni`: **6** (وحدة 2 + `host` 4؛ صافي +2) — `catch_panic_formats_payloads_and_preserves_normal_values` و`close_blocks_on_lifecycle_and_removes_transports_inserted_during_race`.
  - بقية الحزم بلا تغيير في أعدادها: `hdp` 72، `storage` 39، `iscsi` 61، `service` 36، `bridge` 19، `encryption` 20، `secure-transport` 16، `windows/transport` 11، `desktop` 11، `translator` 8، `windows-abi` 8، `control-api` 7، `cache` 7، `windows/connection` 5، `server` 5، `dpapi` 2، `hdp-io` 2.
- `cargo build --workspace --release`: ناجح؛ `hyperdrive-service.exe` = 2,895,872 بايت، SHA-256 `0F4FCDF00592A309A5084CC3847EEA49C457000997116BC9A42042AF3C3ED643`؛ `hyperdrive-desktop.exe` = 7,499,776 بايت، SHA-256 `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130` (لم يُعَد بناؤه)؛ و`target/release/hyperdrive_android.dll` المحلي = 2,185,216 بايت، SHA-256 `10D67D0213A6CF13E1E3548DB8011AF17D7B55E1D829B08AA617F9435B768147` (cdylib لويندوز وليس `.so` أندرويد).
- **اختبارات الدخان:** لم تُعَد على الثنائي الجديد؛ آخر اختبارات دخان (console/iSCSI/desktop) استخدمت بناء الخدمة الأقدم 2,840,576 بايت.
- **الإصدار المنشور:** `v0.1.0-test.1` (id `489124813`، prerelease، tag `e5734c9`) أقدم من هذه التغييرات.

### 16.3 ما بقي مفتوحاً
- **لا تحقق على جهاز/JVM/NDK هنا:** 34 نقطة JNI لم تُستدعَ عبر JVM حقيقي؛ اختبارات الحماية من panic/دورة الحياة والسباق هي اختبارات وحدة Rust فقط؛ لم يُبنَ `.so` أندرويد أو APK ولم يُختبر جهاز/محاكي، ولا إعادة اتصال هاتف/شبكة حقيقية.
- **حد الجلسة:** النقل يسمح بجلسة HDP نشطة واحدة؛ العملاء المقترنون الإضافيون ينتظرون على `session_gate` ويحتلون مقاعد الاتصال؛ العناوين المحلية تشترك في `127.0.0.1`؛ حد الاقتران ما زال يتأثر بخمسة عناوين مختلفة ويتتبع 64 عنواناً.
- **حدود `guard_jni`:** يلتقط unwinds Rust فقط (وليس abort/UB/سوء استخدام FFI)، ويحوّل panic إلى استثناء Java؛ السجلات process-local.
- **تطبيق أندرويد لم يُصلَح في هذه الدفعة:** ما زال يفتح مخازن v1 النصية، أحدث تعديلات Kotlin غير مترجمة هنا، `IdentityStore`/Keystore يلفّ حزمة الهوية فقط، وتبقى فجوات دورة الحياة/زر البدء/`eraseStore` (عدم تدوير UUID)/`PairingStore` (`paired_at_ms=0`)/الرجوع الصامت للتخزين الداخلي/`dataExtractionRules`/release-R8.
- **الباقي الأوسع:** ربط format v2 بـJNI/الخادم/التطبيق مع مفاتيح حجم ملفوفة بـKeystore؛ عزل `KeyHierarchy`/`Vault` القديمين أو إضافة rekey؛ مرتكز أحادي خارجي مضاد للتراجع؛ مراجعة أمنية مستقلة لـAUTH/pairing؛ اختبارات جهاز/SCM/WDK/VM؛ fuzzing مطوّل؛ قياسات أداء حقيقية؛ وCI.

---

## 17. تحديث المتابعة العاشر (2026-12-20): المرتكز الخارجي، إعادة التشفير rekey، تنظيف الفشل وعزل القديم

> يُغلق هذا القسم البنود المفتوحة حول مرتكز التراجع الخارجي، وrekey/تدوير المفاتيح في نواة التخزين، وتنظيف الملفات الجزئية عند فشل الإنشاء/إعادة التشفير، وفصل مساعدات التشفير/الخدمة القديمة عن المسارات الحية. كل الاختبارات هنا Rust على مضيف Windows فقط (لا جهاز أندرويد ولا WDK ولا SCM ولا JVM). الثنائيات المبنية محلياً غير موقّعة وغير منشورة، واختبارات الدخان لم تُعَد على هذا البناء.

### 17.1 ما أُصلح
- **`android/storage-engine/src/anchor.rs` (جديد):**
  - `RollbackAnchor: Debug + Send + Sync` بواجهة `load(&self) -> Result<Option<AnchorRecord>, StoreError>` و`store(&self, record: &AnchorRecord) -> Result<(), StoreError>`؛ `load` تُرجع `Ok(None)` فقط عند غياب أي سجل.
  - `AnchorRecord { disk_uuid: [u8; 16], generation: u64, last_txn: u64, nonce_high_water: u64 }` و`ANCHOR_RECORD_LEN = 84`.
  - `AnchorFile` مرجعي: سجل ثابت `HDXANCH1` (magic 8، إصدار u16=1، محجوز صفري 2، UUID قرص 16، generation 8، last_txn 8، nonce_high_water 8) وSHA-256 على أول 52 بايت؛ الكتابة إلى ملف مؤقت باسم فريد (`create_new`) ثم `sync_all` ثم إعادة تسمية فوق مسار المرتكز مع `sync_all` للمجلد الأب على Unix (best-effort)، وحارس يحذف المؤقت عند الفشل. فك الترميز يرفض الطول/السحر/الإصدار/المحجوز/معرّف القرص الصفري/generation الصفري/عدم تطابق البصمة. **ليس مرتكز ثقة عتادياً**: لا يحمي إذا تراجع المهاجم المخزن وملف المرتكز معاً.
- **`android/storage-engine/src/store.rs`:**
  - مُنشئات/فواتح مرتبطة بالمرتكز: `create_with_anchor`, `create_encrypted_with_anchor`, `create_encrypted_with_key_and_anchor`, `open_with_anchor`, `open_encrypted_with_anchor`, `open_encrypted_with_key_and_anchor`. الإنشاء المرتبط يرفض مرتكزاً موجوداً مسبقاً بـ`AnchorMismatch` قبل إنشاء الملف. الفتح المرتبط يفحص المرتكز بعد أقفال الملف/العملية: غيابه أو اختلاف UUID القرص يعطي `AnchorMismatch`؛ أي حقل مستعاد (`generation` أو `last_txn` أو `nonce_high_water`) أقل من المرتكز يعطي `RollbackDetected`؛ التقدم للأمام يُكتب إلى المرتكز. تحديث المرتكز يتم بعد كل تقدم دائم في `commit_ops`/`checkpoint`/`reserve_nonces`/`flush`/rekey/الفتح المرتبط.
  - `rekey_with_key(&mut self, new_key)` و`rekey_with_password(&mut self, new_password)`: المخزن النصي يعطي `NotEncrypted`، والمفتاح غير الصالح يعطي `Encryption` قبل أي تعديل. تُحسب حقبة `old_epoch + 1` مع ملح عشوائي 32 بايت جديد وتحقق جديد (مفتاح خام أو Argon2id لكلمة المرور الجديدة)، وتستمر التسلسلات من أعلى حجز دائم سابق مقرّباً إلى الحد التالي لمضاعفات 65,536 (لا إعادة تصفير). تُعاد خريطة كل الكتل المادية بما فيها LBAs الموجودة في الـoverlay فقط مع احترام الـTRIM: تُقرأ البيانات من الـoverlay إن وُجدت وإلا تُفكّ بمفتاح القديم وتُشفّر بالجديد وتُكتب إلى ملف مؤقت `create_new` بنفس المجلد مع قفل، ثم checkpoint، ثم superblocks موقّعة بالترتيب (`sync_data` للبيانات وcheckpoint وA ثم `sync_data` للـB)، ثم إعادة تسمية ذرّية فوق المسار القانوني (تعمل على Windows حتى مع الملف المفتوح في الاختبارات)، ثم تبديل المقبض والحالة في الذاكرة وتحديث المرتكز. عند أي فشل قبل إعادة التسمية يحذف حارس `PendingFile` الملف المؤقت ويبقى المخزن الأصلي سليماً.
  - `PendingFile` (RAII): يغلق المقبض ثم يحذف المسار عند الفشل قبل `finish()`؛ يُستخدم في الإنشاء وملف rekey المؤقت. الإنشاء: فحص المرتكز (إن وُجد) → `create_new` والأقفال والطول → كتابة checkpoint slot 0 ثم `sync_data` → superblock A ثم `sync_data` → superblock B ثم `sync_all` → تخزين المرتكز (للإنشاء المرتبط) ثم نزع سلاح الحارس.
  - ترتيب المزامنة: checkpoint يزامن بيانات الـoverlay (`sync_data`) ثم الـcheckpoint ثم A (`sync_data`) ثم B (`sync_data`)؛ `reserve_nonces` يكتب A (`sync_data`) ثم B (`sync_data`)، و`commit_ops` يزامن سجل الـjournal بـ`sync_data`.
- **`android/storage-engine/src/file_io.rs`:** خطاطيف حقن أعطال للاختبار فقط (`#[cfg(test)]`، محلية بالخيط): `WriteFaultAction::{Fail, TornSuccess, TornError}` عبر `fault::scope`/`clear`/`push_write`/`fail_sync_data_after`/`fail_sync_all_after`، مع تمرير `sync_data`/`sync_all` عبر الخطاطيف.
- **`android/storage-engine/src/service.rs`:** ربط `RollbackDetected` و`AnchorMismatch` إلى `codes::INTEGRITY_ERROR` برسالة `"block store encryption, key, or rollback verification failed"`.
- **`windows/encryption/src/lib.rs` + `legacy.rs` (جديد):** نُقلت `KeyHierarchy` و`Vault` و`KeyHierarchyError` و`derive_data_key` ومساعدات HKDF و4 اختبارات وحدة إلى `legacy.rs`، وتُصدَّر فقط عبر `pub mod legacy` (`hyperdrive_encryption::legacy::{KeyHierarchy, KeyHierarchyError, Vault}`) دون إعادة تصدير عليا؛ بقي `EncryptionEngine` ومساعدات format-v2 الحية في `lib.rs`. لا تغيير في العدد (20 اختباراً). اشتقاق مفاتيح الحقب في المساعدات القديمة يستخدم RFC 5869 HKDF-SHA256 (يتغير عن بنى SHA-256 الأقدم؛ لا توجد توافقية اشتقاق محفوظة لأنها مساعدات in-memory/قديمة).
- **`windows/service/src/lib.rs` + `legacy.rs` (جديد):** نُقلت `Service` الاصطناعية إلى `legacy.rs` وتُصدَّر فقط عبر `hyperdrive_service::legacy::Service`؛ بقيت الخدمة الحية والخزنة وقاعدة التحكم دون تغيير. حُدِّثت استيرادات `tests/service.rs` و`tests/encryption.rs`. العدد بلا تغيير (36 للخدمة، 20 للتشفير).
- **`docs/`:** حُدِّثت `BLOCK_STORE_FORMAT.md` (مواصفة السجل والمرتكز وقسم rekey والترتيب)، `ANDROID_STORAGE.md`، `TEST_RESULTS.md`، `KNOWN_LIMITATIONS.md`، `SECURITY_MODEL.md`، `ARCHITECTURE.md`، `BUILD_STATUS.md`، `INSTALLATION_GUIDE.md`، `ISCSI_TARGET.md`، `PERFORMANCE_RESULTS.md`، `AUDIT_AND_ROADMAP.md`، و`android/README.md`/`windows/README.md`.

### 17.2 الاختبارات والتحقق (2026-12-20)
- `cargo fmt --all -- --check`: ناجح.
- `cargo clippy --workspace --all-targets -- -D warnings`: ناجح.
- `cargo test --workspace`: **364 ناجحاً، 0 فشل، 0 متجاهل** (43 استدعاء harness: 34 ثنائي اختبار غير فارغ + 9 أهداف فارغة، و18 مجموعة doc-test بصفر اختبارات doc؛ السجل في `$env:TEMP\opencode\test-workspace.log` بحجم 71,514 بايت و61 سطر نتيجة):
  - `android/storage-engine`: **55** (صافي +16) = وحدة 13 (2 anchor + 2 crypto + 1 format + 8 store) + `service` 4 + `tests/store.rs` 38 (32 سابقاً + 6 جديدة).
    - اختبارات وحدة جديدة: `anchor_record_roundtrip_and_detects_tamper`، `anchor_file_roundtrips_replaces_and_rejects_corruption`، و8 اختبارات store: `creation_failure_cleans_partial_file_and_leaves_anchor_absent`، `torn_journal_commit_error_is_reported_without_applying`، `torn_journal_commit_without_error_is_discarded_on_reopen`، `checkpoint_superblock_a_failure_falls_back_to_backup_with_journal`، `checkpoint_superblock_b_failure_leaves_primary_checkpoint_durable`، `nonce_reservation_failure_keeps_existing_reservation_usable`، `failed_reservation_sync_recovers_conservative_high_water`، `torn_superblock_a_falls_back_to_backup_after_reservation`.
    - اختبارات تكامل جديدة: `anchored_plaintext_store_advances_anchor_and_detects_rollback`، `anchored_encrypted_store_tracks_high_water_and_detects_rollback`، `anchored_open_rejects_missing_or_foreign_anchor_and_updates_stale_anchor_forward`، `rekey_with_key_rotates_epoch_rewrites_dirty_overlay_and_rejects_old_key`، `rekey_with_password_rotates_credentials_preserves_trims_and_updates_anchor`، `rekey_rejects_plaintext_and_invalid_keys_without_corrupting_store`.
  - `windows/encryption`: 20 بلا تغيير (وحدة 4 في `legacy` + encryption 12 + migration 4).
  - `windows/service`: 36 بلا تغيير (وحدة 19 + iscsi 5 + runtime 11 + legacy 1).
  - بقية الحزم بلا تغيير: `hdp` 72، `android/jni` 6، `android/transport` 13، `server` 5، `bridge` 19، `cache` 7، `control-api` 7، `desktop` 11، `dpapi` 2، `hdp-io` 2، `iscsi` 61، `secure-transport` 16، `translator` 8، `windows/transport` 11، `windows-abi` 8، `windows/connection` 5.
- `cargo build --workspace --release`: ناجح؛ `hyperdrive-service.exe` = 2,899,968 بايت، SHA-256 `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`؛ `hyperdrive-desktop.exe` = 7,499,776 بايت، SHA-256 `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`؛ `target/release/hyperdrive_android.dll` المحلي = 2,188,288 بايت، SHA-256 `79C56E810750C7EE143CA760A1C4BCFEF4033CF6D7B72534E4506A7C0BA49FFD` (cdylib ويندوز وليس `.so` أندرويد؛ لم تُستدعَ صادرات JNI الـ34 عبر JVM/جهاز).
- **اختبارات الدخان:** لم تُعَد على هذا البناء؛ آخر اختبارات دخان (console/iSCSI/desktop) استخدمت بناء الخدمة الأقدم 2,840,576 بايت.

### 17.3 ما بقي مفتوحاً
- **المرتكز المرجعي ليس جذر ثقة:** `AnchorFile` ملف ببصمة فقط؛ من يستطيع تراجع المخزن وملف المرتكز معاً لا يُكتشف، وتراجع السوبربلوكات إلى جيل `G` مع بقاء سجلات journal قديمة لنفس الجيل على القرص قد يعيد تشغيلها. يلزم ربط مرتكز عتادي/آمن (TPM/Keystore/secure-element/remote monotonic) خارج نطاق تراجع المهاجم قبل ادعاء حماية كاملة.
- **غير موصول:** لا الخزنة المحلية في خدمة ويندوز ولا `android/jni`/`android/server`/التطبيق تستخدم واجهات المرتكز أو rekey؛ تطبيق أندرويد ما زال يفتح مخازن v1 النصية.
- **rekey كتابة كاملة للملف:** يتطلب مساحة حرة في نفس المجلد وملكية حصرية للـstore، وليس سجل تدوير في المكان؛ اختُبر على مضيف Windows فقط ولم يُختبر ضد انقطاع كهرباء حقيقي أو على أنظمة ملفات أندرويد.
- **الترحيل بين الإصدارات (v1→v2) ما زال غير منفّذ** في طبقة التخزين، وآلة حالة الترحيل sans-I/O في `windows/encryption::migration` ليست موصولة بالخزنة الحية.
- **حدود الاختبار:** حقن الأعطال للاختبار فقط ويحاكي كتابة فاشلة/ممزقة وفشل sync وليس انقطاع كهرباء فعلياً؛ أحدث تعديلات Kotlin غير مترجمة هنا؛ لا NDK `.so`/APK ولا جهاز/JVM؛ لا WDK/SCM/VM.
- **الباقي الأوسع:** ربط format v2 والمرتكز/rekey بـJNI/الخادم/التطبيق مع مفاتيح حجم ملفوفة بـKeystore، CI، اختبارات جهاز/SCM/WDK/VM، fuzzing مطوّل، قياسات أداء حقيقية، ومراجعة أمنية مستقلة لـAUTH/pairing. مساعدات `windows/encryption::legacy` و`windows/service::legacy` تبقى للتوافق/الاختبارات فقط.

---

## 18. تحديث المتابعة الحادي عشر (2026-12-20): ربط format-v2 بـJNI أندرويد وتدفق مفتاح الحجم الملفوف بـKeystore

> يُغلق هذا القسم جزئياً بند ربط تشفير format v2 بـ`android/jni` و`android/app` ومفتاح الحجم الملفوف بـAndroid Keystore (المذكور في 16.3/17.3)، مع إبقاء المرتكزات/rekey والترحيل v1→v2 واختبارات الجهاز/JVM مفتوحة. كل ما هنا اختبارات Rust على مضيف Windows فقط أو تعديلات Kotlin/Java غير مترجمة/غير منفذة على جهاز؛ لم يُبنَ NDK `.so` أو APK، والثنائيات المحلية غير موقّعة وغير منشورة، ولم تُعَد اختبارات الدخان.

### 18.1 ما أُصلح/أُضيف
- **`android/jni/Cargo.toml` و`Cargo.lock`:** أُضيف اعتماد `zeroize = "1.9"` لتصفير نسخة المفتاح داخل حدود JNI.
- **`android/jni/src/lib.rs`:**
  - `NativeHost::open_encrypted(path, config, key: impl AsRef<[u8]>)` (والدالة الداخلية `open_inner` التي تستقبل `Option<JByteArray>` خلفياً) تتحقق من أن طول المفتاح **32 بايت بالضبط** قبل أي وصول لنظام الملفات، وتُرجع `NativeError::InvalidArgument("volume key must be 32 bytes")` دون إدراج أي بايت من المفتاح في الخطأ. تُنسخ بايتات JNI إلى `Zeroizing<Vec<u8>>` وتُمرَّر لنواة التخزين كمفتاح خام.
  - حاصرات حالة على `NativeHost`: `is_encrypted() -> bool`، `key_epoch() -> u64` (تُرجع 0 للمخزن القديم/غير المتاح)، و`format_version() -> u16` (1 أو 2، و0 عند الخطأ).
  - 4 صادرات `extern "system"` إضافية فقط: `nativeOpenServerEncrypted` (وسائط الفتح الـ12 السابقة + `byte[] volumeKey` خلفية)، `nativeEncrypted(handle) -> boolean`، `nativeKeyEpoch(handle) -> long`، و`nativeStoreFormatVersion(handle) -> long`. المجموع **38 تصديراً** (21 مضيف + 17 نقل)، كلها ملفوفة بـ`guard_jni` (تحويل panic إلى `IllegalStateException` برسالة `native panic: ...` مع إرجاع افتراضي آمن)، و`#[allow(unsafe_code)]` على الأغلفة فقط. أُبقيت سلوكيات `NativeOpenConfig`/`NativeError`/`NativeHost::open` والصادرات الـ34 السابقة دون تغيير دلالي.
  - `android/app/src/main/java/com/hyperdrive/mobile/NativeBridge.java` يعكس أسماء وواصفات الصادرات الـ38 (تدقيق مصدر فقط؛ لم يُترجم أو يُستدعَ عبر JVM حقيقي هنا).
- **تدفق التطبيق (Kotlin/Java غير مترجم هنا):**
  - **`VolumeKeyStore.kt` (جديد):** يلفّ مفتاح حجم عشوائياً غير صفري بطول 256 بت بمفتاح Android Keystore AES-256-GCM (الاسم المستعار `hyperdrive_volume_wrapping_key`، تفضيلات `hyperdrive_secrets`، مفتاح `wrapped_volume_key`، كتلة Base64 بطول 62 بايت `[version=1, iv_len=12, iv(12), ciphertext(32+16)]`، AAD `HDX-VOLUME-KEY-V1`) مع `hasWrappedKey`/`load`/`create`/`clear`، تحقق صارم من الإصدار والـIV والأطوال، ورفض استبدال مفتاح ملفوف موجود، وتصفير المصفوفات/المفاتيح غير الصالحة.
  - **`HyperDriveService.kt`:** `openHost` يحمّل المفتاح الملفوف الموجود ويفتح عبر `nativeOpenServerEncrypted`؛ للمخزن الجديد ينشئ مفتاحاً ملفوفاً أولاً؛ للمخزن الموجود بلا مفتاح ملفوف يستخدم مسار `nativeOpenServer` النصي v1 (دون ترحيل صامت أو رجوع بين الوضعين المشفّر والنصي)؛ تُصفَّر مصفوفة المفتاح في Java داخل `finally`. اللقطة تستعلم `nativeEncrypted`/`nativeKeyEpoch`/`nativeStoreFormatVersion`. `eraseStore` يحذف المخزن ويمسح المفتاح الملفوف ويدوّر disk UUID.
  - **`StorageFiles.kt`:** حقول `HostSnapshot` الجديدة `encrypted`/`keyEpoch`/`storeFormatVersion`، ودالة `rotateDiskUuid` بحفظ ذرّي متحقق (checked-commit).
  - **`MainActivity.kt`:** صفّا صيغة المخزن وحقبة المفتاح، ونصوص أمينة توضّح أن المخازن الجديدة مشفّرة format v2 بمفتاح ملفوف بـKeystore وأن المخازن القديمة v1 تبقى نصية بلا ترحيل تلقائي وأن المرتكزات/rekey UI غير موصولة.
- **التوثيق:** حُدّثت `TEST_RESULTS.md` و`ANDROID_STORAGE.md` و`SECURITY_MODEL.md` و`KNOWN_LIMITATIONS.md` و`ARCHITECTURE.md` و`BUILD_STATUS.md` و`BLOCK_STORE_FORMAT.md` و`INSTALLATION_GUIDE.md` و`PERFORMANCE_RESULTS.md` و`ISCSI_TARGET.md` و`README.md` و`android/README.md`/`windows/README.md`/`shared/README.md`/`HOW_TO_USE.md`.

### 18.2 الاختبارات والتحقق (2026-12-20)
- `cargo fmt --all -- --check`: ناجح.
- `cargo clippy --workspace --all-targets -- -D warnings`: ناجح.
- `cargo test --workspace`: **367 ناجحاً، 0 فاشل، 0 متجاهل** (43 استدعاء harness: 34 ثنائي اختبار غير فارغ + 9 أهداف فارغة، و18 مجموعة doc-test بصفر اختبارات doc؛ 61 سطر نتيجة؛ السجل في `$env:TEMP\opencode\test-workspace-sub5.log` بحجم 70,998 بايت):
  - `android/jni`: **9** (وحدة 3 + host 6؛ صافي +3):
    - وحدة جديدة: `encrypted_open_rejects_bad_key_length_before_touching_path` (مفاتيح فارغة/31/33 بايت تُرفض بـ`NativeError::InvalidArgument("volume key must be 32 bytes")` دون بايتات المفتاح في الخطأ، والمسار لا يُنشأ ولا يُلمس).
    - host جديد: `encrypted_host_roundtrip_queries_and_mode_errors` (إنشاء مشفّر بمفتاح 32 بايت، التحقق من `is_encrypted`/`key_epoch == 1`/`format_version == 2`، كتابة FUA ثم flush ثم إعادة فتح وقراءة مطابقة، خطأ المفتاح الخاطئ `WrongKey`، فتح المخزن المشفّر كقديم `Encrypted`، فتح القديم كمشفّر `NotEncrypted`، وحالة القديم `false`/0/1) و`encrypted_create_refuses_existing_file_without_corrupting_store` (رفض الإنشاء فوق ملف موجود بـ`AlreadyExists` مع بقاء بايتات الملف كما هي وإمكانية فتحه وقراءته بالمفتاح الصحيح).
  - `android/storage-engine`: 55 بلا تغيير (وحدة 13 + `service` 4 + `store` 38)؛ `android/transport` 13؛ `android/server` 5؛ `hdp` 72؛ `windows/encryption` 20؛ `windows/service` 36؛ بقية الحزم بلا تغيير.
- `cargo build --workspace --release`: ناجح؛ `hyperdrive-service.exe` = 2,899,968 بايت (SHA-256 `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`) و`hyperdrive-desktop.exe` = 7,499,776 بايت (SHA-256 `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`) دون تغيير؛ `target/release/hyperdrive_android.dll` المحلي = 2,217,984 بايت (SHA-256 `BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`، cdylib ويندوز وليس `.so` أندرويد). **اختبارات الدخان:** لم تُعَد؛ آخرها استخدم بناء الخدمة الأقدم 2,840,576 بايت.

### 18.3 ما بقي مفتوحاً
- **لا تحقق JVM/جهاز/NDK:** الصادرات الـ38 لم تُستدعَ عبر JVM حقيقي أو جهاز؛ تعديلات Kotlin/Java الجديدة (بما فيها `VolumeKeyStore.kt`) غير مترجمة هنا؛ لم يُبنَ `.so` أندرويد أو APK؛ لا اختبار Android Keystore ولا انقطاع طاقة/قتل عملية على جهاز. قد يكون Keystore مدعوماً برمجياً فقط على بعض الأجهزة.
- **المفتاح في الذاكرة:** المفتاح الخام غير الملفوف يعيش في ذاكرة عملية التطبيق/الـnative أثناء فتح المخزن، ونسخ `[u8; 32]` داخل `storage-engine` لم تُصفَّر صراحةً بعد؛ نسخة JNI فقط هي `Zeroizing<Vec<u8>>` ومصفوفة Java تُصفَّر في `finally`.
- **غير موصول بعد:** المرتكز الخارجي وrekey وواجهتهما في التطبيق/الـJNI/الخادم، المرتكز العتادي الآمن (TPM/Keystore/secure-element/remote monotonic)، وترحيل v1→v2؛ المخازن القديمة v1 تبقى نصية دون ترحيل تلقائي أو رجوع بين الوضعين. الخزنة المحلية لخدمة ويندوز ما زالت بلا ربط للمرتكز/rekey.
- **فجوات Android المتبقية:** `HyperDriveService.kt` ما زال ينفّذ بعض نداءات native على الخيط الرئيسي؛ زر البدء معطّل عند حقل سعة غير صالح؛ `PairingStore` يُسقط `paired_at_ms` إلى 0؛ `StorageFiles` يرجع صامتاً للتخزين الداخلي عند غياب الخارجي؛ لا `dataExtractionRules`/`release`/R8/توقيع؛ لا صلاحيات لكل كمبيوتر/إلغاء فردي/قائمة جلسات نشطة؛ لا واجهة QR/SAS/اكتشاف؛ `IdentityStore` بلا تحقق IV/AAD كامل أو معالجة `KeyPermanentlyInvalidatedException`؛ لا فحص مساحة حرة (`StatFs`) ولا SAF.
- **الباقي الأوسع:** مراجعة أمنية مستقلة لـAUTH/pairing؛ اختبارات جهاز/SCM/WDK/VM وDriver Verifier؛ توقيع إنتاجي/attestation؛ fuzzing مطوّل؛ قياسات أداء حقيقية؛ CI (GitHub Actions).

---

## 19. تحديث المتابعة الثاني عشر (2026-12-20): CI عبر GitHub Actions والتحقق المحلي من golden vectors وJVM

> يُضيف هذا القسم أول workflow للـCI ويوثّق تحققاً محلياً من ملف الـworkflow والمتجهات الذهبية و`protocol/jvm-conformance`، مع إصلاح أعداد قديمة في سكربتات الفحص. **لم يُشغَّل الـworkflow على GitHub-hosted runners بعد**، ولا يوجد أي run/status/artifact على GitHub؛ كما لم يُترجم تطبيق أندرويد Kotlin/Compose هنا، ولم يُبنَ NDK `.so` أو APK، ولم تُجرَ اختبارات جهاز/Keystore/انقطاع طاقة/SCM/WDK/VM. كود Rust لم يتغير في هذه الدفعة، وأُعيد تشغيل فحوصه المحلية (367 اختباراً).

### 19.1 ما أُضيف/أُصلح
- **`.github/workflows/ci.yml` (جديد):**
  - المُشغّلات: `push` إلى `main`، و`pull_request`، و`workflow_dispatch`؛ الصلاحيات `contents: read` فقط؛ `concurrency` يلغي التشغيلات المتزامنة السابقة لنفس الـref؛ `CARGO_TERM_COLOR=always` و`RUST_BACKTRACE=1`.
  - **`rust-lint` (`ubuntu-latest`، 30 دقيقة):** تثبيت stable مع `rustfmt`/`clippy`، تخزين Cargo بـ`Swatinem/rust-cache@v2`، ثم `cargo fmt --all -- --check`، و`cargo clippy --workspace --all-targets -- -D warnings`، وفحص انحراف golden vectors بمقارنة `cargo run -q -p hdp --example gen_vectors` مع `protocol/test_vectors/hdp_v1_vectors.json`.
  - **`rust-test` (مصفوفة `ubuntu-latest`/`windows-latest`، `fail-fast: false`، 60 دقيقة):** Ubuntu يشغّل `cargo test --workspace --exclude hyperdrive-service` لأن اختبارات runtime في الخدمة تعتمد على Windows DPAPI (تبقى الحزمة مبنية ومفحوصة بـclippy وبناء release)؛ Windows يشغّل `cargo test --workspace` كاملاً (367 اختباراً متوقعاً) مع خطوة clippy إضافية لمسارات `#[cfg(windows)]`. كلاهما يشغّل `cargo build --workspace --release`، وWindows يرفع `hyperdrive-windows-unsigned-testbuild` (`hyperdrive-service.exe` و`hyperdrive-desktop.exe`، 7 أيام، غير موقّع/للاختبار فقط).
  - **`jvm-conformance` (`ubuntu-latest`، 30 دقيقة):** Temurin Java 17، تخزين Gradle، ثم `bash android/gradlew -p protocol/jvm-conformance --no-daemon --console=plain run` (سكربت الـwrapper غير محفوظ ببت تنفيذ، لذا يُستدعى عبر `bash`).
  - **`android-debug-apk` (`ubuntu-latest`، 60 دقيقة):** Temurin Java 17، تخزين Gradle، تثبيت أهداف Rust الثلاثة (`aarch64-linux-android` و`armv7-linux-androideabi` و`x86_64-linux-android`) و`cargo-ndk --locked`؛ قبول تراخيص SDK وتثبيت `platforms;android-36` و`build-tools;36.0.0` مع تثبيت أحدث NDK من `sdkmanager` إن لم يوجد NDK؛ ثم `bash android/build-native.sh`، ثم `testDebugUnitTest` و`assembleDebug` عبر `bash ./gradlew`، ورفع `hyperdrive-debug-apk-testonly` (`android/app/build/outputs/apk/debug/*.apk`، 14 يوماً؛ APK موقّع بمفتاح debug وللاختبار فقط وليس إصدار إنتاج).
- **إصلاح أعداد قديمة في السكربتات:** `scripts/test.sh` حُدّث من 324 إلى **367** اختباراً في سطر `PASS`، و`scripts/check-env.sh` من 18 إلى **19** حزمة Rust في مساحة العمل.
- **التوثيق:** حُدّثت `TEST_RESULTS.md` (بيئة المضيف، جدول التحقق الإضافي، القسم 8، وقسم جديد 9 للـCI)، و`BUILD_STATUS.md`، و`KNOWN_LIMITATIONS.md`، و`SECURITY_MODEL.md`، و`ANDROID_STORAGE.md`، و`README.md`، و`android/README.md`، و`HOW_TO_USE.md`، و`AUDIT_AND_ROADMAP.md`؛ مع تمييز واضح بين المتحقق محلياً وغير المتحقق على GitHub/أندرويد/ويندوز driver.

### 19.2 الاختبارات والتحقق (2026-12-20)
- `cargo fmt --all -- --check`: ناجح.
- `cargo clippy --workspace --all-targets -- -D warnings`: ناجح.
- `cargo test --workspace`: **367 ناجحاً، 0 فاشل، 0 متجاهل** (0 اختبارات doc؛ السجل في `$env:TEMP\opencode\test-workspace-sub6.log`)؛ لا تغيير في كود Rust منذ دفعة ربط format-v2 بـJNI.
- `cargo build --workspace --release`: ناجح؛ الثنائيات دون تغيير: `hyperdrive-service.exe` = 2,899,968 بايت (SHA-256 `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`)، `hyperdrive-desktop.exe` = 7,499,776 بايت (SHA-256 `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`)، و`target/release/hyperdrive_android.dll` المحلي = 2,217,984 بايت (SHA-256 `BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`، cdylib ويندوز وليس `.so` أندرويد). **اختبارات الدخان لم تُعَد**؛ آخرها استخدم بناء الخدمة الأقدم 2,840,576 بايت.
- **تحقق ملف الـCI محلياً فقط:** `actionlint` v1.7.12 (تنزيل مؤقت غير ملتزم به في `$env:TEMP\opencode\actionlint-1.7.12`) يعيد النجاح بلا ملاحظات على `.github/workflows/ci.yml`؛ وPython 3.13 `yaml.safe_load` يحلل الملف (المفاتيح `name`/`on`/`permissions`/`concurrency`/`env`/`jobs`؛ أربع وظائف: `rust-lint` و`rust-test` و`jvm-conformance` و`android-debug-apk`).
- **تطابق golden vectors محلياً:** ناتج `cargo run -q -p hdp --example gen_vectors` مطابق بايت-لبايت لـ`protocol/test_vectors/hdp_v1_vectors.json` (استُخدم `cmd /c` لأن إعادة توجيه PowerShell 5.1 تكتب UTF-16).
- **تشغيل `protocol/jvm-conformance` محلياً (ليس على GitHub وليس تطبيق أندرويد):** عبر `android\gradlew.bat -p protocol\jvm-conformance --no-daemon --console=plain run` نزّل الـwrapper Gradle 9.8.2 وعمل مع OpenJDK 17.0.19: `PASS: 28 HDP v1 vectors decoded and re-encoded with the JVM CRC32C implementation` و`BUILD SUCCESSFUL in 2m 17s` (السجل في `$env:TEMP\opencode\jvm-conformance-sub6.log`).
- **غير موجود/غير متحقق:** لا توجد أي نتيجة GitHub Actions أو status check أو artifact مرفوع؛ لم يُشغَّل فرع Ubuntu (`--exclude hyperdrive-service`) ولا وظيفة Android SDK/NDK/`cargo-ndk`/Gradle؛ لم يُترجم تطبيق أندرويد Kotlin/Compose (`VolumeKeyStore.kt` و`MainActivity.kt` و`HyperDriveService.kt` و`StorageFiles.kt` و`NativeBridge.java`) هنا؛ لم تُستدعَ الصادرات الـ38 عبر JVM/جهاز حقيقي؛ لا `.so`/APK جديد ولا اختبار Keystore/جهاز/انقطاع طاقة.

### 19.3 ما بقي مفتوحاً
- **الـworkflow بحاجة إلى أول تشغيل فعلي على GitHub-hosted runners** مع تسجيل نتائج الوظائف والـartifacts؛ قد تظهر إخفاقات خاصة ببيئة Ubuntu أو Android SDK/NDK/Gradle أو خطوات الرفع ويجب إصلاحها قبل اعتبار CI مُتحققاً. لا تدّعِ وجود فحوص CI ناجحة على GitHub قبل ذلك.
- **مخرجات CI ليست إصدارات إنتاج:** حزمة Windows المرفوعة غير موقّعة وللاختبار فقط (7 أيام)، وAPK الناتج debug-signed وللاختبار فقط (14 يوماً)؛ لا توقيع إنتاجي ولا attestation ولا SBOM.
- **لا وظائف CI بعد للـWDK/الدرايفر أو جهاز/محاكي أندرويد أو فحص اعتماديات/أسرار أو fuzzing أو قياسات أداء أو مراجعة أمنية مستقلة.** إضافة فحص الاعتماديات/الأسرار والـSBOM تبقى لاحقاً بعد استقرار أول تشغيل.
- **تطبيق أندرويد ما زال غير متحقق:** يجب بناء Kotlin/Compose واختبار `testDebugUnitTest`/APK على مضيف SDK/NDK أو في أول CI، ثم اختبار جهاز حقيقي (Keystore، مفتاح الحجم الملفوف، انقطاع طاقة). الصادرات الـ38 لم تُستدعَ عبر JVM/جهاز، والمرتكزات/rekey ما زالت غير موصولة بالتطبيق، وترحيل v1→v2 غير منفّذ.
- **الباقي الأوسع دون تغيير:** WDK build/توقيع/تثبيت/VM وDriver Verifier؛ SCM/LocalSystem/DPAPI/ACL المرتفعة؛ iSCSI Initiator مايكروسوفت الحقيقي وقياسات الأداء؛ fuzzing مطوّل؛ مراجعة أمنية مستقلة؛ تحديثات/HLK.
