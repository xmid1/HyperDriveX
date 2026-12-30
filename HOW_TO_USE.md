# دليل الاستخدام الكامل — HyperDrive X (How to Use)

**آخر تحديث:** 2026-12-30
**الجمهور:** مستخدم يريد بناء تطبيق الأندرويد في GitHub Codespaces، ربط هاتفه، تجربة كل المسارات على Windows، ثم إرسال النتائج.

> **اقرأ هذا أولاً — حالة التحقق بصدق:**
>
> - **مُتحقَّق منه محلياً على جهاز تطوير Windows (2026-12-20):** `cargo fmt --all -- --check`، `cargo clippy --workspace --all-targets -- -D warnings`، `cargo test --workspace` (**367 اختباراً ناجحاً، 0 فاشل**؛ منها 72 لـ`hdp` و16 لـ`secure-transport` و20 لـ`encryption` و7 لـ`control-api` و5 لـ`windows/connection` و**55 لـ`android/storage-engine`** و**13 لـ`android/transport`** و**9 لـ`android/jni`** و**36 لـ`windows/service`**)، `cargo build --workspace --release` (ثنائيات محلية غير موقّعة وغير منشورة)، مع اختبارات دخان لوضع `--console` مع وبدون iSCSI وlaunch لسطح المكتب نُفّذت على بناء خدمة أقدم (2,840,576 بايت) ولم تُعَد على بناء 2026-12-20؛ بناء الخدمة الأخير `hyperdrive-service.exe` = 2,899,968 بايت (SHA-256 `9E880B82930BE22358E6A4E04BEA1A1FC91B05817964DF0556774B02593D5666`) و`hyperdrive-desktop.exe` = 7,499,776 بايت (SHA-256 `171BCF4F2695C09A20A0E7C91029538BEF3AD07B12BC4A97C0F0D1B53329B130`)، و`hyperdrive_android.dll` المحلي = 2,217,984 بايت (SHA-256 `BBBD92770123321452AE3E03657D2B9522F051FF5EAEE6F4D5149D2CC08D27B3`، وليس `.so` أندرويد). أُضيفت في نواة التخزين واجهات مرتكز تراجع خارجي اختيارية (`RollbackAnchor`/`AnchorFile` المرجعي) وإعادة تشفير كاملة `rekey_with_key`/`rekey_with_password` وتنظيف `PendingFile` واختبارات حقن أعطال الكتابة/المزامنة، وعُزلت مساعدات `KeyHierarchy`/`Vault` القديمة في `hyperdrive_encryption::legacy` و`Service` الاصطناعي في `hyperdrive_service::legacy` (دون تغيير الأعداد). أُضيفت سابقاً تقوية `ControlServer`: رفض ربط non-loopback داخلياً قبل bind، حدّ 16 اتصالاً متزامناً (رد busy وإغلاق عند التشبع)، وحدّ محاولات توكن خاطئة (5 لكل IP/32 عام لكل 60 ثانية، 64 IP متتبع) مع قبول التوكن الصحيح دائماً. نبضات HDP وإعادة الاتصال الكسول عبر `SESSION_RESET` مع الحفاظ على الجلسة وإعادة bootstrap مُطبَّقة ومُختبرة محلياً على loopback فقط. وفي الدفعة الأخيرة رُبط format-v2 بـJNI (`nativeOpenServerEncrypted` وحاصرات التشفير/الحقبة/الصيغة؛ 38 تصديراً) مع تدفق مفتاح الحجم الملفوف بـAndroid Keystore في التطبيق (`VolumeKeyStore.kt`)؛ المخازن الجديدة مشفّرة v2 والمخازن القديمة v1 تبقى نصية بلا ترحيل، لكن تعديلات Kotlin/Java **غير مترجمة هنا** ولم تُستدعَ الصادرات الـ38 عبر JVM حقيقي أو جهاز. التفاصيل في [docs/TEST_RESULTS.md](docs/TEST_RESULTS.md).
> - **CI (GitHub Actions) — مُضاف محلياً وغير مشغَّل على GitHub بعد (2026-12-20):** `.github/workflows/ci.yml` يغطي `fmt`/`clippy`/تطابق golden vectors، اختبارات Rust (Ubuntu مع استثناء اختبارات `hyperdrive-service` المعتمدة على DPAPI + Windows كامل 367 اختباراً) وبناء release، `protocol/jvm-conformance`، وAndroid debug tests/APK artifact باسم `hyperdrive-debug-apk-testonly` (debug/test-only). تحقق محلي: `actionlint` 1.7.12 + YAML parse + تطابق golden vectors + تشغيل `protocol/jvm-conformance` عبر wrapper (Gradle 9.8.2، Java 17.0.19): **28 متجهاً PASS**. لم يُشغَّل workflow على runners GitHub بعد، وتعديلات Kotlin/Java للتطبيق ما زالت غير مترجمة هنا.
> - **تجربة ميدانية أرسلها المستخدم (غير مُعاد إنتاجها على جهاز التطوير):** وصل `service.log` وتشخيصات Desktop من تشغيل `--console` للخدمة (v0.1.0، مجلد البيانات `C:\Users\kabah\AppData\Local\HyperDriveX-Dev`). السجل والتشخيصات يُظهران: اقتران الهاتف `xmidleg` عبر ADB forward إلى `127.0.0.1:41443`، ثم اتصال `ACTIVE` بجلسة `12287393318736183931` بحجم **1 GiB** (`262144` بلوك × `4096` بايت)، هدف iSCSI يعمل على `127.0.0.1:3260` باسم `iqn.2026-01.local.hyperdrive:disk0`، و`active_connections=1`، `active_sessions=1`، `logins=3`، `logouts=2`، `commands=57110`، `scsi_commands=41326`، `reads=27721`، `writes=13222`، `flushes=2`، `unmaps=0`، `bytes_read=1472245760`، `bytes_written=1466130432`، `rejected_logins=0`، `protocol_errors=0`. أفاد المستخدم ببناء APK عبر GitHub Codespaces، وتهيئة القرص GPT/NTFS في Disk Management، وتثبيت Counter-Strike 1.6 على القرص وتشغيله. تحذيرا `control authentication rejected` في البداية (12:09 UTC) كانا من control API قبل نجاح اتصال Desktop، وليسا من iSCSI (`rejected_logins=0`). `allocated_blocks=0` في التشخيصات هو **لقطة وقت الاتصال** من bootstrap الهاتف وليست تخصيصاً حياً. `vault.exists=false` و`gaming_mode=false` و`driver_bridge_configured=false` (هذه المسارات لم تُستخدم في التجربة).
> - **ما زال غير مُتحقَّق منه / ناقص الأدلة (أرسل نواتج القسم 10):**
>   - نواتج `iscsicli SessionList` وDisk Management و`Get-Disk` و`Get-Volume`، واختبار النسخ/البصمة، و`Write-VolumeCache` الخام.
>   - **TRIM/UNMAP:** `unmaps=0` — لم يثبت وصول UNMAP؛ جرّب `Optimize-Volume -DriveLetter <X> -ReTrim -Verbose` (أو `defrag <X>: /L`) وراقب زيادة `unmaps`.
>   - إعادة الاتصال أثناء التركيب (نبضات HDP وإعادة الاتصال الكسول عبر `SESSION_RESET` مُختبرة محلياً على loopback فقط؛ إعادة الاتصال الفعلية على جهاز/شبكة حقيقية ما زالت غير متحققة)، التصدير للقراءة فقط (`iscsi_read_only`)، الفصل عبر `LogoutTarget` وإطفاء الهدف.
>   - **Wi-Fi / USB Tethering:** التجربة استخدمت ADB forward فقط (`127.0.0.1:41443`).
>   - تثبيت الخدمة عبر SCM (`HyperDriveXService` كـ `LocalSystem`) واستخدام Desktop المثبّت بدل وضع console.
>   - **أرقام الأداء:** لا توجد قياسات throughput/IOPS/latency. ذكر "106+ FPS" في Counter-Strike 1.6 هو سلوك لعبة (تعمل غالباً من RAM/GPU بعد التحميل، و`fps_max`/الإعدادات تؤثر عليه) وليس مقياس أداء تخزين؛ للقياس استخدم زمن نسخ + SHA-256 أو `diskspd`.
>   - بناء APK: أفاد المستخدم بنجاحه في Codespaces وتشغيله على الهاتف؛ لم تصل سجلات Gradle/APK الخام بعد، وآخر تعديلات Kotlin لا تزال غير مترجمة على جهاز التطوير هنا.
>   - مسار الدرايفر `HyperDriveVmd` (غير مُتحقَّق، ولا يحتاجه iSCSI).
> - **⚠️ لا تشغّل مسار الدرايفر (`HyperDriveVmd`) على جهازك الأساسي.** مسار iSCSI في هذا الدليل **لا يحتاج** درايفر ولا test-signing ولا تعطيل Secure Boot.
> - **دفعة لاحقة (2026-12-30، مراقب FPS حقيقي وتحسين موارد Game Optimizer):** أُضيفت بطاقة `Game FPS Monitor (ETW present cadence)` داخل `Game Optimizer`. الخدمة تدير جلسة ETW حقيقية صريحة باسم `HyperDriveXFpsMonitor` (لا تبدأ إلا بزر `Start FPS monitor`) وتقرأ أحداث `Microsoft-Windows-DXGI` (`Present_Start`/`PresentMultiplaneOverlay_Start`) و`Microsoft-Windows-D3D9` (`Present_Start`) لكل PID خلال نافذة متحركة 2000 ms، مع تجاهل `DXGI_PRESENT_TEST`، وتعرض متوسط FPS ومتوسط زمن الإطار و`1% low` (تظهر القيم بعد عيّنتين على الأقل)؛ Desktop لا يتصل بـETW ولا يقدّر FPS، بل يستعلم عبر control API كل ثانية تقريباً فقط أثناء فتح القسم ووجود اتصال وتشغيل المراقب وعدم وجود طلب قيد التنفيذ، ويوقفه عند `Stop FPS monitor` أو مغادرة القسم/قطع الاتصال/إغلاق النافذة/إيقاف الخدمة. هذا **قياس Present-call cadence وليس زمن إطار GPU أو scanout**؛ مسارات Vulkan/OpenGL/بعض المحتوى المحمي قد لا تظهر، ولا يوجد injection/hook/anti-cheat bypass. جلسات ETW الحقيقية تحتاج `LocalSystem` (خدمة SCM) أو Administrator مرتفعاً؛ في وضع console غير المرتفع يعيد `fps_monitor_unavailable` بصدق. أُصلح أيضاً استهلاك Gaming Mode: استُبدل `thread::yield_now()` بنوم تعاوني 1 ms بدل 5 ms فقط عند تفعيل Gaming Mode واتصال الهاتف (لا نواة CPU مشغولة)، وأُزيلت حلقة إعادة الرسم غير المشروطة 150 ms من Desktop. محلياً: `cargo fmt --all -- --check` و`cargo clippy --workspace --all-targets -- -D warnings` و`cargo test --workspace` ناجحة (**415 ناجحاً، 0 فاشل، 0 متجاهل**؛ Desktop 30)؛ بُني `hyperdrive-service.exe` (2,980,352 بايت، SHA-256 `5DA6BE7625BEFAA0325D26CC94D904A6584662BFB598F22EAD18986C789A32F7`) و`hyperdrive-desktop.exe` (14,846,464 بايت، SHA-256 `26BA0E05748ABF757E420A87D2CC6C05706E37433785E2F59A19DED51411F8B0`). دخان API غير مرتفع تحقق من `fps_monitor_unavailable` وعدم بقاء جلسة ETW؛ **غير مُتحقَّق:** التقاط ETW إيجابي مرتفع/`LocalSystem` مع لعبة/تطبيق DXGI/D3D9 حقيقي، مقارنة FPS حقيقية، وكلفة CPU/RAM للمراقب. التفاصيل في `docs/TEST_RESULTS.md` القسم 10.24.
> - **دفعة لاحقة (2026-12-30، VM اختباري فقط — درايفر حقيقي وTRIM وETW إيجابي):** على VM اختباري قابل للتدمير فقط ومع توقيع اختباري (ليس توقيع إنتاج)، بُني `HyperDriveVmd` **0.3.1** عبر WDK `10.0.26100.0` دون أخطاء/تحذيرات، ووُقّع بشهادة اختبارية (بصمة `76DF2EA267FA305341397C93C45F47F2EB91272D`) ثم حُمّل بعد إعادة تشغيل نظيفة عبر `oem14.inf` بوصفه `ROOT\HYPERDRIVEVMD\0000` (`Status=OK`، `ProblemCode=0`؛ ما زال `oem12.inf` القديم 0.3.0 موجوداً في مخزن التعريفات). الإصدار 0.3.0 كان يفشل في TRIM بخطأ `StorageWMI 43022`، وأصلح `10749dd` ذلك بإضافة VPD page `0xB2` و`LBPME/LBPRZ` في `READ CAPACITY(16)`؛ الاختبارات المحلية الموجّهة بعد الإصلاح نجحت: `hyperdrive-windows-abi` 8/8 و`hyperdrive-service --test runtime` 12/12. على VM ظهر قرص GPT بحجم 10 GiB (`HDX-a248446ec0a5`) وNTFS `E:` باسم `HDXTest`، وبقيت بصمة `E:\hdx-test.bin` سليمة عبر إعادة التشغيل واستبدال الدرايفر. `Optimize-Volume -ReTrim` نجح (`Retrim: 100% complete`، `Allocations trimmed = 8`، `Total space trimmed = 7.96 GB`)، وعدّاد جسر الدرايفر انتقل من 89 إلى 1190 طلباً مكتملاً مع `failed_requests=0`، وبعد إعادة تشغيل المحاكي/reconnect انخفض `allocated` من 17968 إلى 9777 بلوك (`-8191` بلوك) وظهر `trim_allowed=true`؛ `chkdsk E: /scan` نظيف، وكتابة/قراءة 4 MiB بعد TRIM تطابقت بصمتها، و16 ملفاً بـ`robocopy /MT:8` تطابقت بصماتها جميعاً. هذه ليست قياسات أداء. كما تحقق مسار ETW الإيجابي على VM: خدمة `LocalSystem` (ثنائي الخدمة `7DF4E10D...FBE09`) أنتجت Present حقيقية لـ`msedge.exe` و`dwm.exe` و`hyperdrive-desktop.exe` و`WindowsTerminal.exe` بـ`malformed=0` وتوقفت دون تسريب جلسة ولم تبدأ تلقائياً بعد إعادة تشغيل الخدمة؛ وواجهة Desktop على VM (ثنائي `FD8AEE47...EE8F9C`) عرضت `RUNNING` وقيم `msedge.exe 32.17 FPS` و`dwm.exe 26.45 FPS`، وتحققت Start/Stop ومغادرة التبويب (`running=False`، `etw=ABSENT`). **حدود ما زالت قائمة:** الخلفية كانت محاكي `hyperdrive-virtual-phone` الاختباري بملفات مفاتيح عادية وليست هاتفاً/APK/Keystore حقيقياً؛ إعادة التشغيل كانت نظيفة وليست قطع طاقة فعلياً؛ Driver Verifier، الفصل/الإلغاء/التشبع أثناء I/O، اختبار إزالة/إعادة تثبيت الدرايفر، توقيع الإنتاج/HLK، أدلة iSCSI الخام/المقاييس، والمراجعة الأمنية المستقلة ما زالت معلّقة. التفاصيل في `docs/TEST_RESULTS.md` الأقسام 10.25-10.27. **لا تثبّت الدرايفر الاختباري على جهازك الأساسي أبداً.**
> - **دفعة لاحقة (2026-12-30، Desktop محلياً فقط):** أصبح Desktop يعرض **8 أقسام** بإضافة `Phone Resources` و`Game Optimizer` (وأصبح `Gaming Mode` إعداداً فرعياً داخل `Game Optimizer`). `Phone Resources` تنفّذ مهاماً صريحة على هذا الكمبيوتر فوق مجلد/قرص هاتف مُركَّب يختاره المستخدم: نسخ ملفات من/إلى الهاتف، ضغط/فك ضغط gzip على CPU هذا الكمبيوتر عبر `flate2`، تصفّح/إنشاء مجلد/حذف ملف (مع نافذة تأكيد؛ لا حذف للمجلدات أو الروابط)، وذاكرة `HyperDriveX-Cache` بحصة محدودة (1..=1,048,576 MiB) وإخلاء الأقدم أولاً؛ مسارات نسبية فقط مع رفض traversal/الروابط الرمزية/ملفات `.hdx-part` العالقة، وعامل خلفي واحد متسلسل وسقف 500 عنصر للعرض. **ليست** cache شفافة لويندوز ولا تشغيلاً على CPU الهاتف. `Game Optimizer` يحتفظ بإعداد Gaming Mode الصادق ويضيف `Frame Generation Lab` تجريبياً محلياً على PC فقط (لوحة 320x180 إجرائية، توليد إطارات وسطية بمزج خطي على CPU، 2x/3x/4x، قياس FPS المعروض/المولّد محلياً والـ slots المتخطاة وزمن الحساب)؛ لا يلتقط/يحقن/يتصل بألعاب خارجية ولا يتجاوز anti-cheat ولا يستخدم motion vectors/AI/GPU/الهاتف، وليس ضمان FPS لأي لعبة. أُصلح أيضاً `apply_theme` ليكتب اللوحة المخصصة في فتحتي ثيم egui ويثبّت الثيم المختار. محلياً: `cargo fmt --all -- --check` و`cargo clippy --workspace --all-targets -- -D warnings` و`cargo test --workspace` ناجحة (**398 ناجحاً، 0 فاشل، 0 متجاهل**؛ Desktop 26)؛ بُني `hyperdrive-desktop.exe` (14,751,232 بايت، SHA-256 `9EAAE3EB883450BB5A132580D8EC65066049944E46748AF3C10BD791CAB2D689`) ولم تُعَد بناء ثنائيات الخدمة. دخان واجهة محلي على هذا الجهاز تحقق من الثيم الفاتح/الداكن، مخبر الإطارات 2x (معروض `60.0 FPS`، مولّد `30.0-30.2 FPS`، 6 متخطى، `347 us` متوسط فوق 947 إطاراً) و3x على شاشة 60Hz (معروض `60.0 FPS`، مولّد `60.5 FPS`، 232 متخطى؛ ليس 90 FPS معروضاً)، ومهام Phone Resources على مجلدات مؤقتة. **غير مُتحقَّق:** هاتف حقيقي/APK/Keystore، ضغط أو cache على الهاتف، قرص هاتف مُركَّب فعلياً عبر USB/Wi-Fi، إعادة تشغيل VM، توليد إطارات لألعاب خارجية، وتوقيع إنتاجي/مراجعة أمنية مستقلة؛ التفاصيل في `docs/TEST_RESULTS.md` القسم 10.23.

---

## 0. الخريطة السريعة

| المكوّن | أين يعمل | ما هو |
| --- | --- | --- |
| **HyperDrive Mobile** (APK) | هاتف أندرويد | صاحب التخزين: يفتح مخزن بلوكات sparse/journaled ويستضيفه عبر TLS 1.3 + HDP AUTH |
| **hyperdrive-service.exe** (`HyperDriveXService`) | كمبيوتر Windows | خدمة الخلفية: تتصل بالهاتف، تدير control API، الخزنة المشفرة، وهدف iSCSI |
| **hyperdrive-desktop.exe** (HyperDrive X Desktop) | كمبيوتر Windows | واجهة التحكم (8 أقسام) تتصل بالخدمة عبر `127.0.0.1:47610` |
| **هدف iSCSI** (`windows/iscsi`) | داخل الخدمة، على loopback فقط | يصدّر قرص الهاتف كقرص SCSI قياسي لـ iSCSI Initiator المدمج في Windows |
| **GitHub Codespaces** | سحابة (Linux) | **فقط** لبناء APK الأندرويد وتشغيل اختبارات Gradle |

**تدفق العمل الكامل:**

```text
[1] Codespaces: بناء APK  ──►  تنزيل app-debug.apk وتثبيته على الهاتف
[2] Windows: بناء الخدمة + Desktop وتشغيلهما
[3] الشبكة: Wi-Fi مشترك  أو  USB Tethering  أو  ADB forward
[4] الهاتف: تشغيل الـ host ثم Create pairing code
[5] Desktop: Pair & Connect ← لصق كود HDX1:... ← Pair phone ← Connect ← التأكد ACTIVE
[6] Desktop: اختبار Remote Disk و Encrypted Vault و Phone Resources و Game Optimizer (بما فيها Gaming Mode)
[7] Desktop: iSCSI Target ← Turn iSCSI target on ← LISTENING
[8] Windows (Elevated): iscsicli QAddTargetPortal/QAddTarget/QLoginTarget
[9] Disk Management: Online ← Initialize GPT ← NTFS ← حرف قرص ← اختبار نسخ وتحقق
[10] Detach: iscsicli LogoutTarget ثم Turn iSCSI target off
[11] اجمع النتائج وأرسلها (القسم 10)
```

**خريطة الملفات المهمة في المشروع:**

| المسار | المحتوى |
| --- | --- |
| `HOW_TO_USE.md` | هذا الدليل |
| `docs/ISCSI_TARGET.md` | المرجع الرسمي لهدف iSCSI (النطاق، الأوامر، الأمان، القيود، Verified vs Unverified) |
| `docs/INSTALLATION_GUIDE.md` | بناء وتثبيت الخدمة والدرايفر |
| `docs/SECURITY_MODEL.md` | نموذج التهديد والحدود الأمنية |
| `docs/KNOWN_LIMITATIONS.md` | القيود المعروفة |
| `docs/TEST_RESULTS.md` | نتائج الاختبارات الحالية (آخر تشغيل كامل 415 اختباراً؛ أحدث قسم 10.27) |
| `.github/workflows/ci.yml` | CI عبر GitHub Actions (مضاف ومُتحقق منه محلياً فقط؛ لم يُشغَّل على GitHub بعد) |
| `android/README.md` | تفاصيل تطبيق الأندرويد وبناءه |
| `install.ps1` + `installer/*.ps1` | مثبّتات Windows (تحتاج PowerShell بصلاحيات Admin) |

> **تحذيرات ثابتة:**
> 1. لا تشغّل الملف `installer/quarantine/foreign-polygate-install.sh.txt` أبداً (سكربت غريب معزول للتدقيق فقط).
> 2. لا تلمس مجلد `dev-data/` في المشروع.
> 3. لا تستخدم مجلد `dev-data/` أو أي مجلد داخل المشروع كـ `--data-dir`؛ استخدم مجلداً خارج المشروع (مثل `%LOCALAPPDATA%\HyperDriveX-Dev` أو `%ProgramData%\HyperDriveX`).

---

## 1. المتطلبات الأساسية

### 1.1 الهاتف
- أندرويد **8.0 (API 26) أو أحدث** (`minSdk = 26`، `targetSdk = 36`).
- مساحة تخزين فارغة تكفي للمخزن (المخزن logical/sparse لكن الملف يكبر مع الكتابة حتى حجم السعة المختارة، والافتراضي 10 GB).
- كابل USB (للتثبيت عبر ADB أو لـ USB Tethering).
- ثلاثة خيارات للشبكة: نفس شبكة Wi-Fi مع الكمبيوتر، أو USB Tethering، أو ADB port forwarding.

### 1.2 الكمبيوتر (Windows 10/11)
- **Rust** عبر `rustup` (المشروع استُخدم معه Rust/Cargo 1.97.1 و MSVC toolchain على Windows؛ ثبّت "Desktop development with C++" من Visual Studio Build Tools إن لم يكن MSVC موجوداً).
- PowerShell 5.1+ (موجود افتراضياً).
- صلاحيات Administrator **فقط** عند: تثبيت الخدمة عبر `install.ps1`، وتشغيل أوامر `iscsicli`، وDisk Management، و`Write-VolumeCache`.
- **`adb` (Android Platform Tools)** على Windows — مطلوب لتثبيت الـ APK عبر USB ولطريقة ADB forward. نزّله من موقع Android Developers (Platform Tools) وفكّه مثلاً في `C:\platform-tools`، أو استخدم `adb` الموجود مع Android Studio إن كان مثبتاً.
- **لا تحتاج** WDK ولا Visual Studio الكامل ولا أي درايفر لمسار iSCSI.

### 1.3 GitHub Codespaces
- Codespaces يأتي عادةً بـ Ubuntu/Linux مع Java و Rust؛ ستحتاج **Java 17+**، **Android SDK (platform 36, build-tools 36.x, platform-tools)**، **NDK 27.2.12479018**، **cargo-ndk 4.1.2**، وأهداف Rust الثلاثة للأندرويد.
- **تنبيه مساحة القرص:** بناء Rust + NDK + Gradle يستهلك عدة جيجابايت. إن فشل البناء بخطأ `No space left on device` فغيّر نوع الـ Codespace إلى جهاز أكبر (مثلاً 4-core / 16 GB) من: Codespace → `...` → Change machine type، ثم أعد المحاولة.

---

## 2. الجزء أ — رفع المشروع وبناء تطبيق الأندرويد في GitHub Codespaces

### A1) رفع المشروع إلى GitHub (مرة واحدة)

المشروع على جهازك ليس مستودع Git بعد. من PowerShell في جذر المشروع `D:\HyperDriveX`:

```powershell
cd D:\HyperDriveX
git init
git add .
git status          # راجع القائمة: يجب ألا يظهر target/ ولا *.exe ولا *.apk ولا dev-data/
# إن ظهر dev-data/ ضمن الملفات المجهزة للالتزام، أخرجه من الفهرسة قبل الالتزام:
# git rm -r --cached dev-data
git commit -m "HyperDrive X snapshot for Codespaces Android build"
git branch -M main
git remote add origin https://github.com/<USERNAME>/<REPO>.git
git push -u origin main
```

- ملف `.gitignore` يستثني `target/`، `**/build/`، `*.apk`، `*.exe`، وغيرها؛ لا ترفع الأسرار أو ملفات `control.token` أو `identity.dpapi` أو `dev-data/`.
- أنشئ المستودع على GitHub (Private أو Public) قبل `git push`.
- **بديل أسرع:** GitHub → المستودع → زر `Code` → `Codespaces` → `Create codespace on main`.

### A2) تجهيز الأدوات داخل Codespaces (Terminal)

> نفّذ الأوامر داخل terminal في VS Code (Codespaces). إن أغلقت الـ terminal وفتحت واحداً جديداً ستحتاج إعادة تصدير المتغيرات (أو أضف أسطر `export` إلى `~/.bashrc`).

**1) تحقق من Java و Rust ومساحة القرص:**

```bash
df -h .
java -version 2>&1 | head -n 1
cargo --version 2>/dev/null || echo "NO CARGO"
```

- إن لم توجد Java 17+:
  ```bash
  sudo apt-get update
  sudo apt-get install -y openjdk-17-jdk unzip curl
  export JAVA_HOME=/usr/lib/jvm/java-17-openjdk-amd64
  export PATH="$JAVA_HOME/bin:$PATH"
  ```
- إن لم يوجد Rust/Cargo:
  ```bash
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  source "$HOME/.cargo/env"
  ```
- أضف أهداف الأندرويد و `cargo-ndk`:
  ```bash
  rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
  cargo install cargo-ndk --version 4.1.2 --locked
  cargo ndk --version
  ```
  > ملاحظة: `rust-toolchain.toml` يطلب قناة `stable` مع `rustfmt` و`clippy`؛ سيتم تثبيتها تلقائياً عند أول أمر `cargo` داخل مجلد المشروع.

**2) تثبيت Android SDK + NDK 27.2.12479018:**

```bash
export ANDROID_HOME="$HOME/android-sdk"
export ANDROID_SDK_ROOT="$ANDROID_HOME"
mkdir -p "$ANDROID_HOME/cmdline-tools"
curl -fL -o /tmp/cmdline-tools.zip https://dl.google.com/android/repository/commandlinetools-linux-11076708_latest.zip
rm -rf "$ANDROID_HOME/cmdline-tools/latest"
unzip -q /tmp/cmdline-tools.zip -d "$ANDROID_HOME/cmdline-tools"
mv "$ANDROID_HOME/cmdline-tools/cmdline-tools" "$ANDROID_HOME/cmdline-tools/latest"
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$PATH"
yes | sdkmanager --licenses >/dev/null
sdkmanager "platform-tools" "platforms;android-36" "build-tools;36.0.0" "ndk;27.2.12479018"
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/27.2.12479018"
ls "$ANDROID_NDK_HOME" | head
```

- إن رفض `sdkmanager` اسم `build-tools;36.0.0` (اختلاف إصدارات)، اعرض المتاح وثبّت أحدث 36.x:
  ```bash
  sdkmanager --list | grep "build-tools;36" | head
  sdkmanager "build-tools;36.0.0"     # أو الإصدار 36.x الظاهر في القائمة
  ```
- إن فشل تنزيل `cmdline-tools` (رقم الإصدار قد يتغير): نزّل أحدث `commandlinetools-linux-*-latest.zip` من صفحة Android Studio Command line tools، وضع محتواه في `$ANDROID_HOME/cmdline-tools/latest` بحيث يوجد `bin/sdkmanager`.
- مفيد أيضاً: تحقق من البيئة بسكربت المشروع:
  ```bash
  bash scripts/check-env.sh
  ```

### A3) بناء المكتبات الأصلية (Rust) ثم Gradle

من جذر المشروع في Codespaces:

```bash
cd /workspaces/<REPO_NAME>        # أو المجلد الحالي إن كنت فيه
chmod +x android/gradlew android/build-native.sh
cd android
./build-native.sh
```

**المتوقع:** ينتهي بدون أخطاء ويضع المكتبات الثلاث في `target/jniLibs` (بالنسبة لجذر المشروع):

```bash
ls -lh ../target/jniLibs/*/libhyperdrive_android.so
```
يجب أن ترى `arm64-v8a` و`armeabi-v7a` و`x86_64`.

ثم شغّل اختبارات الوحدة وابنِ APK:

```bash
./gradlew --no-daemon testDebugUnitTest assembleDebug
```

**المتوقع عند النجاح:**
- `testDebugUnitTest`: تنجح اختبارات Kotlin (5 لتحليل السعة + 2 لتنسيق بصمة الاقتران = 7 اختبارات).
- `assembleDebug`: ينتج:
  ```bash
  ls -lh app/build/outputs/apk/debug/app-debug.apk
  ```
- تحقق سريع من أن المكتبات الأصلية داخل الـ APK (اختياري):
  ```bash
  unzip -l app/build/outputs/apk/debug/app-debug.apk | grep 'lib/.*libhyperdrive_android.so'
  ```

> **مهم:** هذا **debug APK** موقّع بمفتاح debug تلقائي (صالح للتثبيت اليدوي والتجربة، وليس للنشر). لا يوجد build release أو توقيع إنتاجي بعد.
>
> **إن ظهر خطأ ترجمة Kotlin** (متوقع احتمالاً لأن آخر تعديلات UI لم تُترجم من قبل): انسخ الرسالة كاملة (اسم الملف + السطر + النص) وأرسلها كما هي. لا تعتبر الـ APK مبنياً حتى ترى `BUILD SUCCESSFUL`.

> **CI جاهز لكن لم يُشغَّل على GitHub بعد (2026-12-20):** أُضيف `.github/workflows/ci.yml` ويعمل عند الدفع إلى `main` أو فتح PR أو يدوياً (`workflow_dispatch`): فحص `cargo fmt --all -- --check` و`cargo clippy --workspace --all-targets -- -D warnings` وتطابق golden vectors؛ `cargo test` وبناء release على Ubuntu (مع استثناء `hyperdrive-service` لأن اختباراته تعتمد على DPAPI الخاص بويندوز) وWindows (كامل 367 اختباراً)؛ `protocol/jvm-conformance` عبر wrapper الموجود في `android/gradlew` مع Java 17؛ ووظيفة `android-debug-apk` (SDK 36 وNDK و`cargo-ndk` وثلاث معماريات ثم `testDebugUnitTest` و`assembleDebug`) ترفع الـ APK كـ artifact باسم `hyperdrive-debug-apk-testonly` لمدة 14 يوماً. **لم يُشغَّل هذا الـworkflow على GitHub-hosted runners بعد** (لا توجد runs/artifacts على GitHub)؛ ما تحقق محلياً فقط: `actionlint` 1.7.12 وYAML parse وتطابق golden vectors وتشغيل `protocol/jvm-conformance` محلياً عبر Gradle wrapper 9.8.2 مع OpenJDK 17.0.19 (**28 متجهاً PASS**). الـ APK الناتج debug/test-only وليس للنشر، ولا يوجد job للدرايفر أو جهاز/محاكي Android أو توقيع أو فحص اعتماديات/أسرار بعد.

### A4) تنزيل APK وتثبيته على الهاتف

**الطريقة 1 — بدون ملف APK على الكمبيوتر (Codespaces → تنزيل → نقل للهاتف):**
1. في VS Code (Codespaces) افتح مستكشف الملفات، اذهب إلى `android/app/build/outputs/apk/debug/app-debug.apk`.
2. اضغط عليه بالزر الأيمن → `Download...` لتنزيله إلى جهاز Windows.
3. انقل الملف إلى الهاتف (كابل USB / Google Drive / أي وسيلة) ثم افتحه على الهاتف وتأكد من السماح بـ "Install unknown apps" للملفات عندما يطلب الهاتف ذلك.

**الطريقة 2 — عبر ADB من Windows (مفضّلة، وتجهّز ADB forward أيضاً):**
1. على الهاتف: `Settings` → `About phone` → اضغط `Build number` 7 مرات لتفعيل `Developer options`.
2. `Settings` → `System` → `Developer options` → فعّل `USB debugging`.
3. وصّل الهاتف بالكمبيوتر بكابل USB، واقبل نافذة "Allow USB debugging?" على الهاتف.
4. من PowerShell على Windows:
   ```powershell
   C:\platform-tools\adb.exe devices
   # يجب أن يظهر serial بجانبه device
   C:\platform-tools\adb.exe install -r .\app-debug.apk
   # المتوقع: Success
   ```

> إن ظهر `adb` أكثر من جهاز استخدم `-s <serial>` قبل كل أمر. إن ظهر `unauthorized` اقبل نافذة التصريح على الهاتف.

---

## 3. الجزء ب — بناء وتشغيل خدمة وبرنامج Windows

كل ما يلي يُنفَّذ على **كمبيوتر Windows** (وليس داخل Codespaces).

### B1) بناء النسخة Release

من PowerShell (بدون حاجة لصلاحيات Admin):

```powershell
cd D:\HyperDriveX
cargo --version
cargo build --release -p hyperdrive-service -p hyperdrive-desktop
```

- للتحقق الكامل من مساحة العمل (اختياري لكن مفضل):
  ```powershell
  cargo fmt --all -- --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  ```
  النتيجة المتوقعة على هذا الكود: **367 passed، 0 failed**.
- النواتج:
  ```text
  target\release\hyperdrive-service.exe
  target\release\hyperdrive-desktop.exe
  ```

### B2) اختبار سريع بدون تثبيت (Console Mode) — **الموصى به للجولة الأولى**

شغّل الخدمة في نافذة PowerShell عادية (غير مرتفعة) مع مجلد بيانات خاص خارج المشروع:

```powershell
cd D:\HyperDriveX
$data = Join-Path $env:LOCALAPPDATA "HyperDriveX-Dev"
New-Item -ItemType Directory -Force $data | Out-Null
.\target\release\hyperdrive-service.exe --console --data-dir $data --bind-addr 127.0.0.1:47610
```

**المتوقع في الـ terminal:**
```text
HyperDrive X service 0.1.0 ready (control API 127.0.0.1:47610, data dir C:\Users\<YOU>\AppData\Local\HyperDriveX-Dev)
Type `stop` and press Enter, or press Ctrl+C, to exit.
```
(بدون سطر iSCSI لأن الهدف متوقف افتراضياً.)

- لإيقاف الخدمة اكتب `stop` ثم Enter (أو Ctrl+C). ستُسجَّل `service stopping` / `service stopped` في السجل.
- **حقن iSCSI لهذه الجلسة فقط** (لا يُكتب في `config.json`): أضف `--iscsi` (وسمياً `--iscsi-bind 127.0.0.1:0` لاختيار منفذ حر تلقائياً):
  ```powershell
  .\target\release\hyperdrive-service.exe --console --data-dir $data --bind-addr 127.0.0.1:47610 --iscsi
  # المتوقع إضافة: iSCSI target listening on 127.0.0.1:3260 (target iqn.2026-01.local.hyperdrive:disk0)
  ```
- لتفعيل iSCSI بشكل دائم استخدم زر الواجهة `Turn iSCSI target on` (القسم 7) أو عدّل `config.json`.

**ملفات مجلد البيانات** (تُنشأ تلقائياً):

| الملف | الوظيفة |
| --- | --- |
| `config.json` | إعدادات الخدمة (عنوان control API، `iscsi_enabled`، `iscsi_bind_addr`، `iscsi_target_name`، `iscsi_read_only`، ...) |
| `control.token` | رمز bearer للـ control API المحلي — **لا تشاركه** |
| `identity.dpapi` | هوية TLS للخدمة محمية بـ DPAPI (للمستخدم الحالي في console mode) |
| `paired_servers.json` | سجل الهواتف المقترنة |
| `vault/` | الخزنة المشفرة format-v2 (`vault.hdx`, `vault.meta.json`, `vault.key.dpapi`) |
| `service.log` | سجل الخدمة |

### B3) فتح HyperDrive X Desktop والاتصال بالخدمة

شغّل التطبيق (نافذة PowerShell أخرى):

```powershell
cd D:\HyperDriveX
.\target\release\hyperdrive-desktop.exe
```

في الشريط العلوي للتطبيق:

| الحقل | القيمة في وضع console أعلاه | القيمة مع الخدمة المثبتة |
| --- | --- | --- |
| `Address` | `127.0.0.1:47610` | `127.0.0.1:47610` |
| `Token file` | `C:\Users\<YOU>\AppData\Local\HyperDriveX-Dev\control.token` | `C:\ProgramData\HyperDriveX\control.token` |
| `Token override` | اتركه فارغاً | اتركه فارغاً |

اضغط `Connect`.
- **المتوقع:** تتحول الشارة إلى `Connected`، وتظهر رسالة مثل `Connected to <service> v0.1.0 at 127.0.0.1:47610`، ويمتلئ قسم `Dashboard`.
- إن ظهر خطأ `Cannot read control token file ...` فراجع مسار `Token file` (أو أن الخدمة فعلاً تعمل وأنشأت الملف).
- **مهم:** لا تلصق قيمة `control.token` في أي مكان عام؛ التطبيق يقرأ الملف بنفسه.

### B4) (اختياري) تثبيت الخدمة كخدمة Windows دائمة

نفّذ من PowerShell **مرتفع (Run as Administrator)** في جذر المشروع (بعد B1):

```powershell
cd D:\HyperDriveX
.\install.ps1
```

- **المتوقع:** ينتهي بـ `HyperDrive X installation finished.` ويطبع:
  - `Service : HyperDriveXService (installed at C:\Program Files\HyperDriveX\hyperdrive-service.exe)`
  - `Data    : C:\ProgramData\HyperDriveX`
  - `Desktop : C:\Program Files\HyperDriveX\hyperdrive-desktop.exe`
- الخدمة تُسجَّل `auto-start` وتعمل بحساب `LocalSystem`، وتُنشئ `%ProgramData%\HyperDriveX` (config, token, identity.dpapi, ...).
- شغّل Desktop من قائمة Start (اختصار `HyperDrive X`) ثم اضغط `Connect` بالإعدادات الافتراضية.
- خيارات أخرى: `.\install.ps1 -SkipDesktop` (خدمة فقط)، `.\install.ps1 -DesktopShortcut` (اختصار على سطح المكتب).
- **لا تستخدم `-WithDriver` على جهازك الأساسي.**
- إلغاء التثبيت (PowerShell مرتفع):
  ```powershell
  .\installer\uninstall-service.ps1              # يزيل الخدمة والبرامج مع إبقاء البيانات
  .\installer\uninstall-service.ps1 -PurgeData   # يحذف أيضاً %ProgramData%\HyperDriveX (الخزنة والاقترانات)
  ```
- ملاحظة: خدمة SCM تعمل بحساب `LocalSystem`؛ خزنة DPAPI التي تنشئها في وضع console تحت حسابك لا تُفتح من خدمة SCM (والعكس) — استخدم وضع كلمة المرور للخزنة إن كنت تنوي التبديل بين الوضعين، أو أنشئ خزنة منفصلة.

---

## 4. الجزء ج — ربط الشبكة بين الهاتف والكمبيوتر (اختر طريقة واحدة)

**فكرة مهمة:** الكمبيوتر هو الذي يتصل بالهاتف (TCP client ← phone listener). الهاتف يستمع على `0.0.0.0:<PORT>` حيث `<PORT>` منفذ عشوائي يظهر في التطبيق. لذلك يجب أن يستطيع الكمبيوتر الوصول إلى **العنوان:المنفذ** المكتوبين في "Advertised phone address" + منفذ الاستماع.

> **تنبيه مهم جداً:** منفذ الاستماع ephemeral (يتغير عند كل `Stop local host` ثم تشغيل جديد). كود الاقتران `HDX1:...` يحتوي على العنوان والمنفذ لحظة إنشائه. لذلك:
> - إن أوقفت الـ host على الهاتف وأعدت تشغيله سيتغير المنفذ على الأغلب.
> - الحل: أنشئ **كود اقتران جديد** من الهاتف ثم `Pair phone` مرة أخرى على نفس الهاتف (يحدّث سجل نفس الهاتف عادةً)، ثم `Connect`. في طريقة ADB أعد أيضاً إنشاء `adb forward` للمنفذ الجديد.

### الخيار 1: Wi-Fi مشترك (الأبسط)

1. وصّل الهاتف والكمبيوتر بنفس شبكة Wi-Fi (ليست شبكة ضيوف معزولة).
2. شغّل الـ host على الهاتف (القسم 5).
3. في بطاقة `Secure pairing` اختر شريحة عنوان IPv4 الخاص بالهاتف (مثل `192.168.1.50`) أو اكتبه في `Advertised phone address`.
4. إن لم يظهر أي عنوان IPv4: الهاتف ليس على Wi-Fi أو الشبكة لا تعطي عنواناً site-local؛ استخدم خيار USB Tethering أو ADB.
5. للتحقق من الوصول قبل الاقتران (اختياري): بعد معرفة المنفذ `<PORT>` من شاشة الهاتف:
   ```powershell
   Test-NetConnection -ComputerName 192.168.1.50 -Port <PORT>
   # ابحث عن: TcpTestSucceeded : True
   ```
   > هذا الاختبار يفتح اتصال TCP بسيطاً ثم يغلقه، لذلك قد يزيد عدّاد `Connections` و`Failed` على شاشة الهاتف بمقدار 1 (طبيعي).

**مشاكل شائعة:** عزل العملاء (AP/Client Isolation) في بعض الراوترات/شبكات الضيوف يمنع الكمبيوتر من الوصول للهاتف → استخدم USB Tethering أو ADB forward. جدار حماية Windows لا يمنع الاتصال الصادر عادةً، لكن إن وُجد جدار حماية طرف ثالث يمنع الاتصال بالشبكة المحلية اسمح به.

### الخيار 2: USB Tethering (بدون Wi-Fi)

1. وصّل الهاتف بالكمبيوتر بكابل USB (بيانات).
2. على الهاتف: `Settings` → `Network & internet` (أو `Connections`) → `Hotspot & tethering` → فعّل `USB tethering`.
3. سينشئ Windows محول شبكة جديد (RNDIS/NCM). تحقق:
   ```powershell
   Get-NetIPConfiguration | Format-List InterfaceAlias, IPv4Address, IPv4DefaultGateway
   ```
4. على الهاتف ستظهر عناوين site-local لمحول الـ tethering (غالباً `192.168.42.x`) ضمن شرائح `Advertised phone address`؛ اختر عنوان واجهة الـ tethering (عادةً يبدأ بـ `192.168.42.`).
5. تذكير: أثناء USB Tethering قد يصبح الهاتف هو البوابة الافتراضية لحركة الإنترنت في Windows؛ أوقف `USB tethering` بعد انتهاء التجربة إن لم ترغب بذلك.

### الخيار 3: ADB Port Forwarding (عبر USB debugging بدون شبكة مشتركة)

مناسب إذا كانت الشبكة معزولة أو لا تريد فتح منفذ على Wi-Fi. الفكرة: `adb forward` يجعل `127.0.0.1:<PORT>` على الكمبيوتر يصل إلى `127.0.0.1:<PORT>` على الهاتف.

1. فعّل `USB debugging` ووصّل الكابل واقبل التصريح:
   ```powershell
   C:\platform-tools\adb.exe devices
   ```
2. شغّل الـ host على الهاتف واقرأ المنفذ من `Listening on port <PORT> · AUTH required` (مثلاً `PORT=41235`).
3. على الكمبيوتر:
   ```powershell
   C:\platform-tools\adb.exe -s <SERIAL> forward tcp:<PORT> tcp:<PORT>
   # مثال: adb -s R58M12345 forward tcp:41235 tcp:41235
   C:\platform-tools\adb.exe forward --list
   # المتوقع سطر يحتوي: <SERIAL> tcp:41235 tcp:41235
   ```
4. في التطبيق على الهاتف: اكتب **يدوياً** في `Advertised phone address` القيمة `127.0.0.1` (لن يظهر 127.0.0.1 ضمن الشرائح لأنها تستثني loopback).
5. ثم `Create pairing code`؛ سيحتوي الكود على `127.0.0.1:<PORT>`، والكمبيوتر سيتصل بـ `127.0.0.1:<PORT>` عبر adb forward.
6. **قيود:**
   - إذا توقف الـ host وأعدت تشغيله وتغير المنفذ، أزل القديم وأضف الجديد ثم أعد الاقتران بكود جديد:
     ```powershell
     C:\platform-tools\adb.exe -s <SERIAL> forward --remove tcp:<OLD_PORT>
     C:\platform-tools\adb.exe -s <SERIAL> forward tcp:<NEW_PORT> tcp:<NEW_PORT>
     ```
   - إذا فصلت الكابل أو أعدت تشغيل `adb server` ستحتاج إعادة تنفيذ `adb forward`.
   - لا تستخدم `adb reverse` (المطلوب هو forward من الكمبيوتر إلى الهاتف).

---

## 5. الجزء د — تشغيل التطبيق على الهاتف والاقتران

### D1) أول تشغيل
1. افتح تطبيق **HyperDrive Mobile**.
2. عند أول بدء host سيطلب Android 13+ إذن الإشعارات (`POST_NOTIFICATIONS`) — اسمح به كي تعمل خدمة المقدمة والإشعار الدائم بشكل صحيح.
3. يُفضَّل تعطيل تحسين البطارية لتطبيق HyperDrive Mobile (`Settings` → `Apps` → `HyperDrive Mobile` → `Battery` → `Unrestricted`) لمنع قتل الخدمة أثناء الاختبار الطويل.

### D2) إعدادات التخزين (بطاقة `Storage & policy`)
- **السعة:** شرائح جاهزة `10 GB` و`30 GB` و`64 GB` و`128 GB`، أو `Custom size` مع `Unit` (`MB` / `GB` / `TB`). الافتراضي `10 GB`، والمدى 1 MB إلى 16 TB.
  - السعة منطقية وsparse: الملف لا يأخذ 10 GB فوراً، بل يكبر مع الكتابة.
  - **إذا كان هناك مخزن موجود مسبقاً** فسعته محفوظة ولا يمكن تغييرها إلا بحذفه: زر `Erase local store...` → تأكيد `Erase store` (يحذف كل البيانات نهائياً). الحجم المختار حالياً يُستخدم فقط عند إنشاء مخزن جديد.
- **`Read-only mode`:** عند تشغيله يُعلن المخزن للقراءة فقط ويرفض الكتابة ويطفئ TRIM.
- **`Allow TRIM`:** يسمح للكمبيوتر بإرسال HDP UNMAP. للاختبار الكامل اتركه مفعّلاً ومع `Read-only mode` مطفي.
- أثناء عمل الـ host تكون هذه الإعدادات مقفلة (`The local host is running. Stop it to change capacity or policy settings.`).

### D3) تشغيل الـ host
- في بطاقة `Host controls` اضغط:
  - `Create and start local host` (أول مرة)، أو
  - `Open existing local host` (إذا كان المخزن موجوداً).
- **المتوقع:**
  - شارة الحالة أعلى الشاشة تصبح `Running`.
  - `Live storage status` يعرض `Host is running and the TLS listener is accepting connections.` مع بطاقات: `Capacity`، `Allocated`، `Committed`، `Pending`، وتفاصيل `HDP state`، `Store file` (غالباً `hyperdrive.hdx`)، `Journal used`، `Store generation`، `Recovery`، `Policy`.
  - إشعار دائم: `HyperDrive Mobile` مع زر `Stop sharing`.
  - بطاقة `Secure pairing` تعرض: `Listening on port <PORT> · AUTH required` وعدّادات `Paired computers: 0 · Active sessions: 0` و`Connections 0 · Sessions 0 · Pairings 0 · Failed 0`.
- **إن كان زر البدء معطلاً:** الحقل `Custom size` غير صالح (رسالة مثل `Minimum size is 1 MB.` أو `Maximum size is 16 TB.`)؛ أدخل رقماً صالحاً (مثلاً `10` مع `GB`).
- ملاحظة معروفة: فتح الـ host قد يحدث على الخيط الرئيسي للتطبيق؛ إن تجمدت الواجهة لحظات عند الضغط فانتظر ثم أعد المحاولة وأبلغني إن تكرر أو ظهر ANR.

### D4) إنشاء كود الاقتران على الهاتف
1. في `Secure pairing` → حقل `Advertised phone address`: اختر عنوان الهاتف المناسب لطريقة الاتصال (أو اكتبه؛ في ADB اكتب `127.0.0.1`).
2. اضغط `Create pairing code`.
3. **المتوقع:** تظهر بطاقة `One-time pairing code`:
   - الكود يبدأ بـ `HDX1:` (نص طويل base64url، الصقه كاملاً).
   - جملة: `Paste this code on the Windows client. It expires at HH:MM:SS (phone local time) and can be used once.`
   - زرّان: `Copy code` و`Cancel`.
4. الكود **صالح حتى دقيقتين (120 ثانية) ومرة واحدة فقط**، والصلاحية تُفحص بساعة الهاتف. إذا انتهى اضغط `Cancel` ثم أنشئ كوداً جديداً.

### D5) الاقتران والتوصيل من Windows Desktop
1. في HyperDrive X Desktop افتح قسم `Pair & Connect`.
2. في بطاقة `Pair a phone`:
   - الصق الكود كاملاً في مربع النص (النص الإرشادي `HDX1:...`).
   - اختياري: اكتب اسماً مميزاً في `Display name` (مثال `Kitchen Phone`).
   - اضغط `Pair phone`.
3. **المتوقع:** تظهر رسالة نجاح مثل:
   `Paired with <name> at 192.168.1.50:41235. You can connect from the paired list.`
   > في هذه الخطوة الخدمة على Windows تتصل فعلياً بالهاتف (TLS 1.3 + تبادل الاقتران) بمهلة 5 ثوانٍ. إن ظهر خطأ مثل `connect 192.168.1.50:41235: ...` فالمشكلة شبكة/عنوان/منفذ أو انتهاء صلاحية الكود/استخدامه مسبقاً.
4. في بطاقة `Paired phones (1)` سيظهر صف الهاتف (الاسم، `Endpoint`، `Server id`، `Paired (UTC)`، `Last connected (UTC)`، أزرار `Connect` و`Forget`).
5. اضغط `Connect` في صف الهاتف.
6. **المتوقع:**
   - رسالة مثل: `Connected to <name> (session <id>, <N> blocks of 4096 bytes, read_only=false)`.
   - في `Dashboard`: بطاقة `Remote connection` تعرض `Connected` وتفاصيل الجلسة (`ACTIVE`).
   - على الهاتف: `Paired computers: 1 · Active sessions: 1` وعدّاد `Pairings` أصبح 1.
   - في `Remote Disk` تظهر بطاقة `Session geometry`.

### D6) ملاحظات أمان الاقتران
- كود `HDX1:...` مثل كلمة مرور مؤقتة: لا تشاركه ولا تنشره (بطاقة الكود تُخفي الحقول الحساسة من بعض لوحات المفاتيح لكن ذلك ليس حماية كاملة).
- الهاتف يخزّن بصمات الشهادات المقترنة؛ كل كمبيوتر يُقترن مرة عبر كود جديد.
- TLS 1.3 مع certificate pinning، لكن بروتوكول HDP AUTH المقترح **ما زال بانتظار مراجعة أمنية مستقلة** (لا تدّعِ أنه مُدقَّق أمنياً).
- المخازن الجديدة التي ينشئها التطبيق تُشفَّر at-rest بصيغة **format v2 (AES-256-GCM)** بمفتاح حجم عشوائي ملفوف عبر Android Keystore؛ بينما تبقى المخازن القديمة **format v1 نصية** وتُفتح دون تشفير وبلا ترحيل تلقائي. تعديلات Kotlin/Java الأخيرة **غير مترجمة/غير مختبرة على جهاز هنا**، وTLS يحمي النقل لا البيانات المخزنة على الهاتف.
- **النسيان:**
  - من Desktop: زر `Forget` بجانب الهاتف → تأكيد `Forget phone` (يفصل الجلسة ويحذف السجل من الخدمة؛ الهاتف قد يظل يعرض البصمة حتى تنساها منه).
  - من الهاتف: زر `Forget paired computers...` → تأكيد `Forget all` (يحذف كل البصمات ويغلق الجلسات؛ كل الكمبيوترات ستحتاج كوداً جديداً).

---

## 6. الجزء هـ — اختبار الأقسام الأخرى في Desktop

> قبل الاختبار تأكد من: شارة `Connected` أعلى التطبيق، والهاتف `Active sessions: 1`.

### 6.1 `Dashboard`
- يعرض ملخص الخدمة والهاتف والـ driver bridge (سيكون `Not configured` / غير نشط لأننا لم نثبّت درايفر) والخزنة وبطاقة `iSCSI target`.
- أزرار: `Refresh status`، `Copy diagnostics` (ينسخ تقريراً نصياً كاملاً — ستحتاج هذه القيمة في القسم 10)، `Open Game Optimizer`، وروابط `Manage` و`Open iSCSI Target`.
- **المتوقع:** `Phone connection`/`Remote connection` = `Connected`.

### 6.2 `Remote Disk` — اختبار القراءة/الكتابة عبر HDP
1. راجع `Session geometry`: `Block size 4096 bytes`، `Capacity` (افتراضياً 10 GB = 2,621,440 blocks)، `Policy`: `Read/write · TRIM allowed` (حسب إعدادات الهاتف).
2. في `Block I/O`:
   - `LBA`: `0`
   - `Block count`: `4` (المدى المسموح ظاهر بجانبه، افتراضياً `1..=256`)
   - `FUA (flush through after write)`: اتركه غير محدد أولاً، وجرّبه في مرة ثانية.
   - `Write pattern`: اكتب مثلاً `HyperDrive-X test pattern 0123456789` (يتكرر لملء البلوكات المطلوبة).
3. اضغط `Write pattern` → المتوقع رسالة نجاح.
4. اضغط `Read` → في بطاقة `Read preview` يظهر ملخص وحجم، وتحته hexdump لأول 512 بايت؛ يجب أن ترى بايتات النص الإنجليزي للنمط في بداية الـ hex (تظهر كأعمدة ASCII على اليمين).
5. اضغط `Flush` → المتوقع نجاح.
6. اضغط `Unmap (TRIM)...` مع LBA `0` وBlock count `1` → نافذة تأكيد `Unmap remote blocks?` → اضغط `Unmap blocks` → ثم `Read` لنفس النطاق: يجب أن ترى أصفاراً (UNMAP يصفّر البلوكات منطقياً).
7. على الهاتف لاحظ تغيّر `Allocated`/`Committed` و`Pending` (يعود 0 بعد انتهاء العمليات). ملف `hyperdrive.hdx` يكبر على الهاتف بمقدار ما كُتب فعلياً.

> إذا كان `Read-only mode` مفعّلاً على الهاتف تُعطَّل أزرار الكتابة وUnmap وتظهر رسالة تحذير. إذا كان `Allow TRIM` مطفيّاً يُعطَّل زر Unmap.

### 6.3 `Encrypted Vault` — الخزنة المحلية المشفرة (مستقلة عن الهاتف)
- إن لم تكن موجودة: بطاقة `Create encrypted vault`:
  - `Capacity (MiB)`: مثلاً `64`
  - `Display name`: اختياري
  - `Key custody`: اختر `Password (Argon2id)` (مع `Password`) أو `DPAPI (current Windows user)`.
  - اضغط `Create encrypted vault` (قد يستغرق الاشتقاق Argon2id ثوانٍ).
- عند القفل: `Vault is locked` → `Unlock` بكلمة المرور أو `Unlock with DPAPI`.
- بعد الفتح: `Vault block I/O`: `LBA`، `Block count` (1..=1024)، `Durability` (`journal` أو `data`)، `Write pattern`، ثم أزرار `Write pattern`، `Read`، `Flush`، `Trim...` (تأكيد `Trim blocks`)، `Lock vault`.
- **قيود مهمة:** وضع DPAPI مربوط بحساب Windows الذي أنشأ الخزنة (الخدمة المثبتة تعمل كـ `LocalSystem`، ووضع console يعمل بحسابك)؛ لا يمكن فتح خزنة أنشأتها في وضع console من خدمة SCM بالـ DPAPI. استخدم `Password (Argon2id)` إن كنت ستنتقل بين الوضعين.
- الخزنة المحلية format-v2 مشفرة فعلياً (AES-256-GCM)؛ وعلى الهاتف تُنشئ النسخة الحالية من التطبيق مخازن جديدة مشفّرة format-v2 أيضاً بمفتاح حجم ملفوف بـAndroid Keystore، بينما تبقى المخازن القديمة (format v1) نصية بلا ترحيل تلقائي (تعديلات Kotlin غير مترجمة/غير مختبرة على جهاز هنا).

### 6.4 `Game Optimizer` — إعداد Gaming Mode ومراقب FPS حقيقي ومخبر توليد الإطارات (تجريبي محلي)

يضم هذا القسم ثلاث بطاقات رئيسية:

**أ) `Frame Generation Lab (experimental, PC-local)` — يعمل دون اتصال بالخدمة:**
1. `Source cadence`: اختر 10–60 FPS (مثلاً 30).
2. `Intermediate factor`: اختر `2x` أو `3x` أو `4x` (مثلاً 2x مع 30 = هدف 60 FPS). لا يمكن تغيير الإعدادين أثناء التشغيل؛ أوقف ثم شغّل من جديد.
3. اضغط `Start frame lab` → تظهر شارة `RUNNING` ولوحة اختبار إجرائية 320x180 مع إطارات وسطية مدمجة خطياً على CPU هذا الكمبيوتر.
4. اقرأ القياسات:
   - `Displayed FPS (lab canvas frames shown)`: الإطارات التي عُرضت فعلاً على لوحة المخبر.
   - `Generated FPS (in-between frames inserted)`: الإطارات الوسطية التي حُسبت فعلاً.
   - `Cumulative frames: presented / generated / source`، و`Skipped output slots (UI could not present in time)`، و`Interpolation compute (PC CPU, software blend)` (متوسط زمن الحساب).
5. `Stop frame lab` يوقف المخبر، و`Reset frame lab` يمسح النتيجة (متاح بعد الإيقاف).

- **قياس محلي فعلي (2026-12-30 على شاشة 60Hz):** عند 2x (30 مصدر → هدف 60) ظهر `Displayed FPS` = `60.0` و`Generated FPS` = `30.0–30.2` مع 6 slots متخطاة ومتوسط `347 us` فوق 947 إطاراً مولّداً. عند 3x (هدف 90) ظهر `Displayed FPS` = `60.0` و`Generated FPS` = `60.5` مع **232 slot متخطى** (الجدولة التصقت بمراحل وسطية على شاشة 60Hz)؛ هذا ليس 90 FPS معروضاً.
- **بصدق:** المخبر للوحة اختبار داخلية فقط؛ لا يلتقط ولا يحقن ولا يعمل overlay داخل ألعاب خارجية (مثل Rocket League)، ولا يتجاوز anti-cheat/DRM، ولا يستخدم motion vectors أو AI أو GPU أو الهاتف، ولا يضمن FPS لأي لعبة. المزج الخطي يسبب ghosting، وتحديث الشاشة/vsync قد يحدّ الإطارات المعروضة، والـ slots المتخطاة لا تُحسب كإطارات مولّدة. الأرقام أعلاه قياسات مخبر محلي وليست FPS لعبة.

**ب) `Game FPS Monitor (ETW present cadence)` — يتطلب اتصالاً بالخدمة:**
1. اتصل بالخدمة (`Connect`) ثم افتح `Game Optimizer`؛ بطاقة المراقب تظهر حالة `IDLE`/`STOPPED` مع شرح وحدود القياس. زر `Start FPS monitor` معطّل قبل وجود حالة من الخدمة (أو عند عدم الاتصال).
2. اضغط `Start FPS monitor`. تبدأ الخدمة جلسة ETW حقيقية صريحة باسم `HyperDriveXFpsMonitor` وتقرأ أحداث العرض `Present_Start`/`PresentMultiplaneOverlay_Start` من `Microsoft-Windows-DXGI` و`Present_Start` من `Microsoft-Windows-D3D9`، وتتجاهل `DXGI_PRESENT_TEST`.
3. شغّل تطبيقاً/لعبة تعرض عبر DXGI (D3D10/11/12) أو D3D9. يعرض الجدول (أعلى 12 عملية) الأعمدة `Process`، `PID`، `Presented FPS`، `Avg frame time`، `1% low FPS`، و`Presents (window / total)`، وعند اختيار صف يظهر تفاصيل آخر `Present` وعمره (`Last present`) خلال نافذة متحركة 2000 ms؛ لا تظهر قيمة FPS حتى تتوفر عيّنتان على الأقل في النافذة، وتظهر القيم المفقودة كـ`measuring`.
4. `Stop FPS monitor` يوقف الجلسة. المراقب يتوقف أيضاً تلقائياً عند مغادرة قسم `Game Optimizer` أو قطع الاتصال أو إغلاق النافذة أو إيقاف الخدمة؛ لا يبدأ تلقائياً أبداً، ولا يستعلم Desktop إلا نحو مرة كل ثانية أثناء فتح القسم والاتصال والتشغيل وعدم وجود طلب آخر قيد التنفيذ.
- **بصدق:** هذا **Present-call cadence** حقيقي لكل عملية، وليس زمن إطار GPU ولا معدل عرض الشاشة (scanout). لا يظهر إلا التطبيقات التي تعرض عبر DXGI أو D3D9؛ Vulkan وOpenGL وبعض مسارات الالتقاط/الـoverlay/المحتوى المحمي قد تكون غائبة أو منقوصة. لا يوجد injection/hook/frame generation ولا تجاوز anti-cheat.
- **الصلاحيات:** جلسات ETW الحقيقية تتطلب حساب خدمة `LocalSystem` (خدمة SCM) أو Administrator مرتفعاً. عند تشغيل `--console` بدون رفع ستحصل على خطأ صادق `fps_monitor_unavailable` (`access denied (error 5)`) ويظهر في `Last FPS monitor error`؛ لا تُختلق أرقام. المسار الموجب المرتفع/`LocalSystem` مع لعبة حقيقية **غير مُتحقَّق منه محلياً بعد** (`docs/TEST_RESULTS.md` القسم 10.24).

**ج) `Gaming Mode latency preset` — يظهر بعد الاتصال بالخدمة:**
- الزر `Turn Gaming Mode on` / `Turn Gaming Mode off` يحفظ الخيار في `config.json` ويظهر في التشخيصات.
- **حقيقته:** يغيّر فقط سلوك حلقة الـ driver bridge: عندما يكون Gaming Mode مفعّلاً والهاتف متصلاً، يطلب الـ bridge نوماً تعاونياً 1 ms بدل النوم العادي 5 ms بين استطلاعات الخمول (لا `busy-spin` ولا نواة CPU مشغولة). **لا يسرّع iSCSI ولا Remote Disk** ولا يوجد درايفر مثبت هنا، لذا الـ bridge سيكون `Not configured`/غير نشط. دقة الاستيقاظ الفعلية تعتمد على Windows timer resolution، والاستفادة من زمن الاستجابة غير مُقاسة.
- Gaming Mode لا يبدأ مراقب FPS ولا يبقي جلسة ETW تعمل. تجنّب ادعاءات FPS/anti-cheat؛ لا يوجد bypass ولا وعود أداء. بطاقتا `Driver bridge status` و`Install and play games — honest checklist` إرشاديتان فقط.

### 6.5 `Phone Resources` — ملفات وذاكرة على قرص الهاتف (مهام PC-side صريحة)

> يتطلب قرص هاتف مُركّباً ومُهيأً (مثلاً بعد W3) أو أي مجلد تختاره؛ هذه الصفحة لا تنشئ أقساماً/أحرف أقراص. اختبار 2026-12-30 جرى على مجلدات مؤقتة على هذا الكمبيوتر فقط، ولم يُختبر على هاتف حقيقي عبر USB/Wi-Fi.

**ما هي:** نسخ ملفات من/إلى مسار الهاتف، وضغط/فك ضغط gzip، وتصفح/إنشاء مجلد/حذف ملف، وذاكرة `HyperDriveX-Cache` بحصة محدودة. كل العمليات **صريحة وعلى هذا الكمبيوتر (CPU الخاص به)**؛ ليست cache شفافة لويندوز ولا تشغيلاً لحساب/ضغط على الهاتف.

**الخطوات:**
1. في `Phone mount & cache folder`:
   - `Phone mount / folder`: أدخل جذر القرص/المجلد (مثل `H:\` أو `D:\PhoneMount`) ثم `Browse phone`.
   - `Cache quota`: الحصة بالـ MiB (1..=1,048,576).
   - `Cache subfolder (relative)`: افتراضياً `HyperDriveX-Cache`؛ `Refresh cache` يعرض الاستخدام، و`Open cache folder` يتصفح مجلد الذاكرة.
2. من `Transfer, compress, and cache`:
   - **Local file → phone:** اكتب `Local file` و`Destination on phone (relative; blank = current browser folder + file name)` ثم:
     - `Copy to phone`: نسخ مباشر.
     - `Compress to phone (.gz)`: ضغط gzip على هذا الكمبيوتر (يضيف `.gz` إن لم يكن موجوداً).
     - `Put in cache`: نسخ الملف إلى مجلد الذاكرة؛ يُنشئ المجلد تلقائياً عند أول استخدام، ويُخلي أقدم الملفات فقط عند الحاجة للبقاء ضمن الحصة.
   - **Phone file → local PC:** `Phone file (relative)` (أو اختر ملفاً من المتصفح بزر `Select`) و`Local folder` ثم `Copy from phone` أو `Decompress from phone (.gz)` (يقبل `.gz` فقط ويكتب الاسم الأصلي؛ gunzip على هذا الكمبيوتر). تُنشأ المجلدات المحلية المطلوبة تلقائياً.
3. في `Phone browser`: `Up`/`Refresh folder`، و`New folder` + `Create folder` لإنشاء مجلد نسبي، و`Open` لدخول مجلد، و`Select` لملء حقل `Phone file (relative)`، و`Delete...` لملف (يفتح تأكيد `Delete phone file?`؛ لا تُحذف المجلدات أو الروابط).
4. في `Phone tasks`: قائمة انتظار المهام تعمل بمهمة واحدة متسلسلة على خيط خلفي مع شريط تقدم/حالة (`QUEUED`/`RUNNING`/`DONE`/`FAILED`) و`Clear finished`.

**قيود مهمة:**
- المسارات على الهاتف **نسبية فقط** إلى الجذر المختار؛ تُرفض المسارات المطلقة و`..`/`.` وروابط symlink/reparse points والملفات الخاصة وأي مسار يخرج عن الجذر. القائمة تُظهر أول 500 عنصر فقط (افتح مجلداً فرعياً لتضييق العرض).
- الكتابة تمر عبر ملف مؤقت `.hdx-part` (إنشاء حصري، flush ثم `sync_all`، ثم إعادة تسمية)؛ أي `.hdx-part` عالقة تُرفض ولا تُستأنف، والملفات الموجودة خارج الذاكرة لا تُستبدل صامتاً. داخل الذاكرة يُستبدل ملف منتظم بالاسم نفسه إن وُجد، وتُحذف أقدم الملفات (حسب وقت التعديل) فقط عند الحاجة للحصة.
- الذاكرة إدارة مجلد عادية على المسار المختار؛ ليست cache نظام ملفات ولا تحمي من فكّ القرص/انقطاع الطاقة.
- لا يتصل هذا القسم بخدمة `hyperdrive-service` ولا ببروتوكول الهاتف؛ إذا كان الهاتف عبر iSCSI/الدرايفر فأنشئ الحجم/الحرف في Disk Management أولاً. الأداء على هاتف حقيقي عبر USB/Wi-Fi غير مُقاس.

### 6.6 `Logs`
- `Entries` (1..=1000) ثم `Refresh logs`، و`Copy visible logs` ينسخ الجدول (`Seq`, `Timestamp (UTC)`, `Level`, `Message`). نفس السجلات تُكتب في `service.log` داخل مجلد البيانات.

---

## 7. الجزء و — تشغيل هدف iSCSI وربطه في Windows (المسار الموصى به للقرص)

> **تذكير (محدَّث بعد التجربة الميدانية 2026-12-19):** Microsoft iSCSI Initiator الحقيقي مع هدف iSCSI جرى في تجربة ميدانية أفاد المستخدم بنجاحها عبر ADB forward (`127.0.0.1:41443`)، وسجل الخدمة والتشخيصات يُظهران جلسة نشطة و41,326 أمر SCSI دون أخطاء بروتوكول. **ما زال غير مُتحقَّق:** نواتج Disk Management/NTFS الخام، TRIM/UNMAP (`unmaps=0`)، إعادة الاتصال، التصدير للقراءة فقط، Wi-Fi/Tethering، وتثبيت SCM. الخطوات أدناه تبقى المرجع، والمسار لا يحتاج درايفر ولا test-signing ولا تغيير Secure Boot.

### W1) تفعيل الهدف من Desktop
1. في sidebar اختر `iSCSI Target`.
2. الحالة الابتدائية: شارة `DISABLED` والزر `Turn iSCSI target on`.
3. اضغط `Turn iSCSI target on`.
4. **المتوقع:**
   - الشارة تصبح `LISTENING`.
   - بطاقة `Target`:
     - `Enabled true`، `Listening true`
     - `Configured address 127.0.0.1:3260`
     - `Listen address 127.0.0.1:3260`
     - `Target IQN iqn.2026-01.local.hyperdrive:disk0`
     - `Exported read-only false`
   - بطاقة `Target metrics` تبدأ أعدادها بالصفر ثم تزيد بعد كل عملية.
   - بطاقة `Attach in Windows (elevated)` تعرض الأوامر وزر `Copy commands`.
5. **إن ظهر خطأ أحمر** `Last iSCSI error: ...` (مثلاً `iSCSI target failed to start: ... address already in use`): المنفذ 3260 مشغول. الحلول:
   - اعرف المشغّل: `Get-NetTCPConnection -LocalPort 3260 -ErrorAction SilentlyContinue | Select-Object LocalAddress, LocalPort, State, OwningProcess`
   - أو غيّر `iscsi_bind_addr` في `config.json` (مثلاً `"127.0.0.1:3261"`) وأعد تشغيل الخدمة، أو للاختبار السريع في console: `--iscsi-bind 127.0.0.1:3261` (عندها استخدم المنفذ الجديد في أوامر `iscsicli`).
   - ثم أعد المحاولة بالزر (إعادة المحاولة مدعومة).
6. إن لم يكن هناك هاتف متصل سيظهر تحذير: `No phone is connected. Windows can log in to the target, but SCSI commands report NOT READY until a phone connects.` — لذلك شغّل الهاتف واتصل أولاً.
7. بدائل التفعيل:
   - console: أضف `--iscsi` (ذاكرة فقط، لا يُحفظ في `config.json`).
   - ملف `config.json` (بعد إيقاف الخدمة): `"iscsi_enabled": true`، واختياري `"iscsi_read_only": true` لجعل القرص للقراءة فقط، و`"iscsi_bind_addr": "127.0.0.1:3260"`، و`"iscsi_target_name": "iqn.2026-01.local.hyperdrive:disk0"`.

### W2) الأوامر في نافذة Elevated Command Prompt
افتح **Command Prompt بصلاحيات Administrator**: اضغط `Win+X` ثم اختر `Terminal (Admin)` أو `Windows PowerShell (Admin)` ثم اكتب `cmd` إن أحببت. (في PowerShell المرتفع يمكنك أيضاً تشغيل نفس أوامر `iscsicli` مباشرة.)

الأوامر (نفس ما ينسخه زر `Copy commands`، مع القيم الافتراضية):

```bat
REM Run these in an elevated Command Prompt on this PC.
iscsicli QAddTargetPortal 127.0.0.1 3260
iscsicli QAddTarget iqn.2026-01.local.hyperdrive:disk0
iscsicli QLoginTarget iqn.2026-01.local.hyperdrive:disk0
REM Then open Disk Management (diskmgmt.msc), initialize the disk as GPT,
REM create an NTFS volume, and assign a drive letter.
```

- أسطر `REM` مجرد تعليقات (يتجاهلها cmd).
- إن كان الـ IP/المنفذ مختلفين (مثلاً غيّرت `iscsi_bind_addr`) استخدم القيم الظاهرة في بطاقة `Target` أو انسخ الأوامر بالزر `Copy commands`.
- **التحقق من نجاح كل خطوة** (لا تعتمد على نص الرسالة فقط لأن نص `iscsicli` يختلف بين إصدارات Windows):
  ```bat
  iscsicli ListTargetPortals
  iscsicli ListTargets
  iscsicli SessionList
  ```
  - `ListTargetPortals` يجب أن يُظهر `127.0.0.1` والمنفذ `3260`.
  - `ListTargets` يجب أن يُظهر `iqn.2026-01.local.hyperdrive:disk0`.
  - `SessionList` يجب أن يُظهر جلسة (Session) مع Target Name وSession Id.
- **المتوقع على Desktop بعد `QLoginTarget`:** عدّاد `Logins` يزيد (1)، `Connections / sessions` تظهر اتصالاً/جلسة (1 / 1 normal, 0 discovery)، وتزيد `Commands`/`SCSI` تدريجياً.
- إن ظهر أن الـ portal أو target "already exists" فهذا يعني أنها مضافة من محاولة سابقة — تابع إلى `QLoginTarget`.
- إن ظهر خطأ في `QLoginTarget` راجع قسم استكشاف الأخطاء (القسم 9).

### W3) Disk Management: Online → Initialize GPT → NTFS → حرف قرص

1. افتح Disk Management: `Win+X` → `Disk Management`، أو نفّذ `diskmgmt.msc`.
2. ستجد قرصاً جديداً بحجم مساحة مخزن الهاتف (مثلاً ~10 GB للـ 10 GB الافتراضي)، ويظهر عادةً باسم العتاد `HYPERDRV` / `X Mobile Disk` (من SCSI INQUIRY؛ قد يظهر كـ "Disk N" مع حجم مطابق).
   > **تحذير ذهبي:** تأكد 100% أنك تتعامل مع القرص ذي الحجم المطابق لمخزن الهاتف. لا تلمس Disk 0 أو أي قرص داخلي/خارجي آخر. العمليات التالية تمس القرص المُصدَّر من الهاتف فقط.
3. إذا كان القرص `Offline`: اضغط بزر الفأرة الأيمن على مربع اسم القرص (يسار الصف) → `Online`.
4. اضغط بزر الفأرة الأيمن على اسم القرص → `Initialize Disk` → اختر `GPT (GUID Partition Table)` → `OK`.
   - رسالة "This will erase all data on the selected disk" تخص القرص المُصدَّر (مخزن الهاتف)؛ إن كانت فيه بيانات سابقة على الهاتف فستُفقد.
   - إن ظهر القرص بالفعل `Online` ومهيأً (GPT) من تجربة سابقة، يمكنك تخطي التهيئة.
5. على المساحة `Unallocated`: زر أيمن → `New Simple Volume...` → `Next` → الحجم الافتراضي كامل → `Next` → اختر حرف قرص (مثلاً `H:`) → `Next` → نظام الملفات `NTFS`، `Quick Format` (كافٍ لأول تجربة) → `Next` → `Finish`.
6. انتظر انتهاء التهيئة. **المتوقع:** يظهر حجم `H:` (أو الحرف الذي اخترته) بحالة `Healthy` في Disk Management وفي `This PC`.

### W4) اختبار الاستخدام الفعلي

**أ) تحقق من النظام:**
```powershell
Get-Disk | Format-Table -Auto Number, FriendlyName, Size, PartitionStyle, OperationalStatus, BusType
Get-Volume | Format-Table -Auto DriveLetter, FileSystemLabel, FileSystem, HealthStatus, Size, SizeRemaining
```
(استبدل `H` في الأوامر التالية بحرفك.)

**ب) نسخ ملف والتحقق من البصمة (SHA-256) — PowerShell عادي:**
```powershell
$src = Join-Path $env:TEMP 'hdx-test-64m.bin'
$dst = 'H:\hdx-test-64m.bin'
$rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
$buf = New-Object byte[] (1MB)
$fs = [System.IO.File]::Create($src)
for ($i = 0; $i -lt 64; $i++) { $rng.GetBytes($buf); $fs.Write($buf, 0, $buf.Length) }
$fs.Flush($true); $fs.Close()
$elapsed = Measure-Command { Copy-Item -LiteralPath $src -Destination $dst -Force }
"Copy seconds: $([math]::Round($elapsed.TotalSeconds, 2))"
"Source SHA256: $((Get-FileHash -LiteralPath $src -Algorithm SHA256).Hash)"
"Dest   SHA256: $((Get-FileHash -LiteralPath $dst -Algorithm SHA256).Hash)"
```
- **المتوقع:** القيمتان متطابقتان، والملف يظهر في `H:` بحجم 64 MB.
- لاحظ أن `Copy seconds` مجرد قياس فضولي لهذا الملف وليس Benchmark معتمداً؛ لا تستنتج أرقام أداء نهائية.

**ج) تفريغ ذاكرة الكتابة المؤقتة (يتطلب PowerShell مرتفع):**
```powershell
Write-VolumeCache -DriveLetter H
```
- **المتوقع:** ينجح ويزيد عدّاد `Flushes` في بطاقة `Target metrics`.

**د) قراءة الملف من القرص (اختبار قراءة حقيقي عبر NTFS):**
```powershell
(Get-FileHash -LiteralPath 'H:\hdx-test-64m.bin' -Algorithm SHA256).Hash
Remove-Item -LiteralPath 'H:\hdx-test-64m.bin' -Force
```
- **المتوقع:** نفس البصمة، ثم حذف الملف ينجح. حذف الملفات على NTFS قد يولّد UNMAP/TRIM تلقائياً (يزيد `Unmaps` أو `Writes`)؛ لتحفيزه صراحة (PowerShell مرتفع واختياري):
  ```powershell
  Optimize-Volume -DriveLetter H -ReTrim -Verbose
  ```
- راقب في Desktop: `Reads`، `Writes`، `Flushes / unmaps`، `Commands`، `SCSI`، و`Rejected logins` (يجب أن يبقى 0) و`protocol errors` (المتوقع 0؛ أي زيادة تستحق الإبلاغ مع `Last target error`).

**هـ) اختبار حجم أكبر (اختياري):** كرر نسخ ملف 256 MB أو 1 GB (عدّل الحلقة `$i -lt 256` مع `1MB` لكل تكرار) لاختبار الكتابة متعددة القطع (multi-chunk) فوق Wi-Fi/Tethering.

### W5) الفصل (Detach) والتنظيف

قبل إيقاف هدف iSCSI أو فصل الهاتف أو إيقاف الخدمة:

1. أغلق أي برامج/نوافذ تستخدم `H:`.
2. من Command Prompt مرتفع:
   ```bat
   iscsicli SessionList
   iscsicli LogoutTarget <SessionId>
   ```
   - `<SessionId>` هو الرقم الظاهر في عمود Session Id من `SessionList`.
   - أو بديل رسومي: `iscsicpl` → تبويب `Targets` → اختر الجلسة → `Disconnect`.
3. **المتوقع:** الجلسة تختفي من `SessionList` ويختفي القرص من Disk Management خلال لحظات؛ وعدّاد `Logouts` يزيد في Desktop.
4. الآن من Desktop: `iSCSI Target` → `Turn iSCSI target off`.
   - **المتوقع:** الشارة `DISABLED`، ورسالة: `iSCSI target disabled. Any Windows iSCSI session using this target loses its disk until you re-enable it and log in again.`
   - لا تُطفئ الهدف أثناء وجود جلسة/قرص مفتوح؛ وإلا سيختفي القرص فوراً وقد تحصل على أخطاء I/O.
5. إيقاف الخدمة:
   - console mode: اكتب `stop` + Enter في نافذة الخدمة.
   - خدمة مثبتة: PowerShell مرتفع `Stop-Service HyperDriveXService` (أو أبقها تعمل إن أردت متابعة الاختبار).

> ملاحظة عن iSCSI Initiator في Windows: لا تضبط "Favorite Targets"/Auto Login لهذا الهدف (لأنه على loopback وقد يكون الهدف متوقفاً عند إقلاع الويندوز). إن أردت تنظيف الإدخالات يمكنك حذفها من `iscsicpl` (أو `iscsicli RemoveTarget <iqn>` و`iscsicli RemoveTargetPortal 127.0.0.1 3260`) بعد الخروج من الجلسة.

### W6) اختبارات متقدمة (بعد نجاح W3/W4)
- **فصل الهاتف أثناء التركيب:** مع وجود القرص `H:` مفتوحاً على Windows، على الهاتف اضغط `Stop local host` (أو `Stop sharing` من الإشعار). المتوقع نظرياً: Desktop يفقد الاتصال، عمليات I/O على `H:` تفشل (NOT READY / I/O error). سجّل ما تراه بالضبط.
- **إعادة التوصيل:** أعد تشغيل الـ host على الهاتف (سيتغير المنفذ!) → كود اقتران جديد → `Pair phone` على نفس الهاتف → `Connect` → `QLoginTarget` مرة أخرى إن لزم → Disk Management `Online` إن أصبح القرص Offline. المتوقع أن يعرض Windows تغيير الوسيط (medium-changed) وتعود القراءة. سجّل ما إذا عاد القرص تلقائياً أم احتاج خطوات.
- **القراءة فقط:** فعّل `Read-only mode` على الهاتف (يتطلب إيقاف الـ host ثم تشغيله وكود اقتران جديد) أو `iscsi_read_only: true` في `config.json` ثم أعد تشغيل الخدمة. المتوقع: القرص يظهر Read-only في Disk Management/diskpart، ومحاولة الكتابة تفشل بخطأ write-protect (SCSI sense `07/27/00`). أعد الإعداد الطبيعي بعد التجربة.
- **إيقاف TRIM من الهاتف:** `Allow TRIM` off → يجب أن يرفض الهدف UNMAP (`05/20/00`).

---

## 8. الجزء ز — مسار الدرايفر `HyperDriveVmd` (اختياري — VM اختباري فقط)

> **تحذير:** لا تثبّت الدرايفر unsigned/test-signed على جهازك الأساسي ولا تعطّل Secure Boot أو driver signature enforcement على جهاز أساسي. مسار iSCSI في القسم 7 لا يحتاج أي من ذلك. الدرايفر **غير مُتحقَّق منه** (لم يُبنَ أصلاً مقابل WDK حقيقي هنا).

إن أردت لاحقاً تجربة مسار الدرايفر في **VM اختباري قابل للحذف (Windows 11 x64)**:

1. المتطلبات في الـ VM: Visual Studio 2022 مع WDK مطابق + Windows SDK + WDK Visual Studio extension + PowerShell مرتفع + snapshot.
2. في الـ VM فقط:
   ```powershell
   bcdedit /set testsigning on
   shutdown /r /t 0
   ```
3. بعد إعادة التشغيل، من PowerShell مرتفع في جذر المشروع داخل الـ VM:
   ```powershell
   .\driver\build-driver.ps1             # يبني -> artifacts\driver\Release\x64\HyperDriveVmd
   .\driver\sign-driver-test.ps1         # شهادة اختبار + توقيع catalog
   .\driver\install-driver.ps1           # pnputil + ربط الجهاز
   # ثم فعّل driver bridge في الخدمة: install.ps1 -WithDriver أو شغّل service مع --driver-bridge
   ```
4. اتبع `driver/vm-test-plan.md` و`driver/README.md`، ولا تعتمد على أي نتيجة قبل نجاح الاختبار في الـ VM. التفاصيل في [docs/INSTALLATION_GUIDE.md](docs/INSTALLATION_GUIDE.md) القسم 4.

---

## 9. استكشاف الأخطاء (Troubleshooting)

### 9.1 بناء Codespaces / Gradle
| العَرَض | السبب المحتمل | الحل |
| --- | --- | --- |
| `No space left on device` | القرص الافتراضي لا يكفي | غيّر نوع الـ Codespace لجهاز أكبر ثم أعد التثبيت/البناء |
| `SDK location not found` أو `sdkmanager: command not found` | `ANDROID_HOME`/`PATH` غير مصدَّرين في هذا الـ terminal | أعد تنفيذ أسطر `export` (أو أضفها إلى `~/.bashrc`) |
| `Failed to find Build Tools revision ...` | إصدار build-tools مختلف عن الافتراضي لـ AGP | `sdkmanager --list | grep "build-tools;36"` ثم ثبّت 36.x المطلوب |
| `NDK ... not found` أو linker errors | `ANDROID_NDK_HOME` خاطئ | تأكد من `ls "$ANDROID_HOME/ndk/27.2.12479018"` وأعد التصدير |
| خطأ ترجمة Kotlin | آخر تعديلات UI لم تُترجم سابقاً | انسخ الخطأ كاملاً (ملف/سطر/رسالة) وأرسله — هذه أول ترجمة فعلية |
| `cargo ndk` بطيء/يفشل | أول تنزيل لـ crates + compilation | أعد المحاولة وتحقق من `cargo ndk --version` |

### 9.2 بناء/تشغيل Windows
| العَرَض | السبب المحتمل | الحل |
| --- | --- | --- |
| `hyperdrive-service is not running under the Service Control Manager; starting in console mode` | شغّلت الـ exe بدون `--console` | طبيعي؛ يبدأ بوضع console. استخدم `--console` لإسكات الرسالة |
| Desktop: `Cannot read control token file ...` | مسار `Token file` لا يطابق مجلد بيانات الخدمة | صحّح حقل `Token file` (مثلاً `%LOCALAPPDATA%\HyperDriveX-Dev\control.token`) |
| Desktop: `Connection to ... failed` | الخدمة غير مشغلة أو منفذ control مختلف | شغّل الخدمة وتأكد من `Address` = `127.0.0.1:47610` |
| Desktop `Connect`/الأزرار معطلة | هناك عملية قيد التنفيذ (`request(s) in flight`) | انتظر انتهاء العملية ثم أعد المحاولة |
| `--bind-addr must be a loopback address` | عنوان control API غير loopback | استخدم `127.0.0.1:<port>` فقط |
| `install.ps1`: `Run this script from an elevated PowerShell` | PowerShell غير مرتفع | افتح PowerShell كـ Administrator |

### 9.3 الهاتف والاقتران
| العَرَض | السبب المحتمل | الحل |
| --- | --- | --- |
| زر بدء الـ host معطّل | حجم غير صالح في `Custom size` | أدخل قيمة بين 1 MB و16 TB (مثلاً `10` + `GB`) |
| `No Wi-Fi IPv4 address detected...` | لا واجهة site-local (بيانات فقط/طيران) | Wi-Fi أو USB Tethering أو اكتب `127.0.0.1` مع ADB forward |
| `pairing ... invalid pairing offer` | الكود ناقص/ملصوق خطأً/بدون `HDX1:` | انسخ الكود كاملاً بزر `Copy code` |
| فشل الاقتران: `connect <ip>:<port>: ...` | عنوان/منفذ غير قابل للوصول، أو الـ host متوقف، أو `adb forward` غير موجود/قديم | تحقق من `Test-NetConnection` أو أعد `adb forward`؛ تأكد أن الـ host `Running` وأن العنوان/المنفذ صحيحان |
| فشل الاقتران: `server rejected pairing` (expired/used) | انتهت صلاحية الكود (> دقيقتين) أو استُخدم مرة | أنشئ كوداً جديداً وأعد المحاولة بسرعة |
| `Connect` يفشل بعد إعادة تشغيل الـ host على الهاتف | المنفذ ephemeral تغيّر والـ endpoint المخزّن قديم | كود اقتران جديد + `Pair phone` (يحدّث السجل) ثم `Connect` |
| انقطاع متكرر | توفير طاقة/شاشة/Wi-Fi sleep | اجعل البطارية `Unrestricted`، أبقِ الهاتف مشحوناً وأبقِ الإشعار الدائم |
| بطاقة/شريحة `HDX1:` لا تظهر بعد الـ host | `transportRunning` false | أعد فتح التطبيق وتحقق من `Transport error` وأرسل النص |

### 9.4 iSCSI و Windows Initiator
| العَرَض | السبب المحتمل | الحل |
| --- | --- | --- |
| `Last iSCSI error: iSCSI target failed to start: ... already in use` | المنفذ 3260 مشغول | `Get-NetTCPConnection -LocalPort 3260`؛ غيّر `iscsi_bind_addr` في `config.json` وأعد تشغيل الخدمة أو استخدم `--iscsi-bind 127.0.0.1:3261` |
| الشارة `NOT RUNNING` مع `Enabled true` | فشل بدء الهدف عند الإقلاع | راجع `Last iSCSI error` وصحّح الإعداد ثم أعد التفعيل |
| `iscsicli QLoginTarget` يفشل | الهدف غير `LISTENING`، أو منفذ/عنوان خاطئ، أو CHAP مضبوط على الـ Initiator | تأكد من الحالة `LISTENING`، واستخدم القيم من بطاقة `Target`؛ أزل أي إعداد CHAP لهذا الهدف (الهدف يقبل `AuthMethod=None` فقط) |
| الجلسة تنجح لكن لا يظهر قرص | Phone غير متصل (NOT READY) أو القرص Offline | تأكد من `Active sessions: 1` على الهاتف؛ في Disk Management اعمل `Online` وأعد الفحص (Action → Rescan Disks) |
| Disk Management يظهر القرص `Read Only`/فشل الفورمات | `Read-only mode` على الهاتف أو `iscsi_read_only: true` | أطفئ الوضع للقراءة فقط على الهاتف (ثم أعد الاتصال) أو عدّل `config.json` وأعد تشغيل الخدمة |
| أخطاء I/O بعد قطع الهاتف | طبيعي: الهدف يرجع NOT READY | أعد توصيل الهاتف؛ بعد re-login يجب أن يعود القرص (medium changed UA) |
| `Access is denied` أو `You do not have administrative privileges` من `iscsicli` | نافذة غير مرتفعة | افتح Command Prompt/PowerShell كـ Administrator |
| `LogoutTarget` يقول الحجم مستخدم | برامج/نوافذ مفتوحة على `H:` | أغلقها ثم أعد `LogoutTarget` |
| أخطاء `MSiSCSI` | خدمة iSCSI Initiator متوقفة/معطلة | `Get-Service MSiSCSI`؛ إن كانت Stopped شغّلها (تُشغَّل عادةً عند الطلب) |
| بطء شديد | متوقع: HDP بطلب واحد في الذكرى، عبر TLS إلى الهاتف، ثم iSCSI فوق loopback | لا تتوقع أداء قرص محلي؛ وثّق الوقت فقط |

---

## 10. الجزء ح — ما الذي ترسله لي بعد انتهاء التجربة

> **حالة الاستلام (2026-12-19):** وصل `service.log` + تشخيصات Desktop، وأفاد المستخدم بنجاح بناء APK في Codespaces، والاقتران عبر ADB forward، وتهيئة القرص GPT/NTFS، وتثبيت Counter-Strike 1.6 وتشغيله. **المطلوب تكميله:** البنود التالية وخصوصاً 10.4 (نواتج `iscsicli`/Disk Management/`Get-Disk`/`Get-Volume`، اختبار نسخ + SHA-256، و`Optimize-Volume -ReTrim` لرؤية `unmaps` تزيد)، وبناء APK/سجلاته. **لا ترسل** `control.token` أو `identity.dpapi`.

أرسل لي النتائج منظمة حسب المراحل التالية (انسخ النصوص كما هي، مع الصور عند الحاجة):

### 10.1 نتائج بناء Codespaces
- هل نجح `./build-native.sh`؟ (نعم/لا + آخر 30 سطراً عند الفشل)
- هل نجح `./gradlew --no-daemon testDebugUnitTest assembleDebug`؟ (نعم/لا)
  - إن فشل: **نص خطأ Kotlin/Java كاملاً** (الملف والسطر والرسالة).
  - إن نجح: أرقام الاختبارات (`tests completed`) وحجم `app-debug.apk`:
    ```bash
    ls -lh android/app/build/outputs/apk/debug/app-debug.apk
    unzip -l android/app/build/outputs/apk/debug/app-debug.apk | grep 'lib/.*libhyperdrive_android.so'
    ```
- هل ثُبّت الـ APK على الهاتف وفتح بدون Crash؟ إن حدث Crash:
  ```powershell
  C:\platform-tools\adb.exe logcat -d -t 400 | Select-String -Pattern "AndroidRuntime|hyperdrive|FATAL" -Context 0,12
  ```

### 10.2 لقطات/أرقام الهاتف
- صورة (Screenshot) لشاشة التطبيق بعد `Running` (تُظهر `Listening on port <PORT> · AUTH required` والعدّادات).
- صورة أو نص أخطاء `Storage error` / `Transport error` إن وُجدت.
- بعد الاتصال: قيم `Paired computers`، `Active sessions`، `Connections`، `Sessions`، `Pairings`، `Failed`، و`Capacity/Allocated/Committed/Pending`.
- بعد اختبار Remote Disk: قيم `Allocated` و`Committed`.

### 10.3 نتائج Windows Desktop
- اضغط `Copy diagnostics` في `Dashboard` والصق الناتج في ملف/رسالة (يحتوي `service_version`, `connection...`, `iscsi.enabled`, `iscsi.running`, `iscsi.listen_addr`, `iscsi.target_name`, `iscsi.metrics.*`, `vault...`).
- من `Logs` → `Copy visible logs` أو أرفق `service.log` من مجلد البيانات (في وضع console: `%LOCALAPPDATA%\HyperDriveX-Dev\service.log`).
- نتائج اختبار `Remote Disk` (نجاح Write/Read/Flush/Unmap + هل ظهر النمط في hexdump؟).
- نتائج `Encrypted Vault` إن جربتها (نوع الحفظ Password/DPAPI، نجاح Create/Write/Read/Flush/Trim/Lock/Unlock).
- **لا ترسل** `control.token` ولا `identity.dpapi` ولا أي أسرار.

### 10.4 نتائج iSCSI الحقيقية (الأهم)
من PowerShell مرتفع (أو Command Prompt مرتفع) انسخ النواتج:
```powershell
iscsicli ListTargetPortals
iscsicli ListTargets
iscsicli SessionList
Get-Service HyperDriveXService, MSiSCSI -ErrorAction SilentlyContinue | Format-Table -Auto Name, Status, StartType
Get-Disk | Format-Table -Auto Number, FriendlyName, Size, PartitionStyle, OperationalStatus, BusType
Get-Volume | Format-Table -Auto DriveLetter, FileSystemLabel, FileSystem, HealthStatus, Size, SizeRemaining
```
- ناتج الأوامر الثلاثة `QAddTargetPortal` / `QAddTarget` / `QLoginTarget` (نص كامل أو لقطة).
- هل ظهر القرص في Disk Management؟ ما الاسم والحجم والحالة (Offline/Online)؟
- هل نجحت `Initialize Disk` → GPT؟ هل نجح `New Simple Volume` → NTFS → الحرف؟
- نتيجة اختبار النسخ: `Copy seconds`، بصمة المصدر، بصمة الوجهة (متطابقتان؟)، نتيجة `Write-VolumeCache`، ونتيجة الحذف/`Optimize-Volume -ReTrim`.
- قيم `Target metrics` في Desktop قبل/بعد الاختبار: `Connections / sessions`، `Commands`، `Reads`، `Writes`، `Flushes / unmaps`، `Logins / logouts`، `Rejected logins`، `protocol errors`، و`Last target error` إن وُجد.
- نتيجة `LogoutTarget` و`Turn iSCSI target off`.
- نتائج اختبارات W6 إن نفّذتها (فصل الهاتف أثناء التركيب، إعادة التوصيل، القراءة فقط، إيقاف TRIM).
- الصق أي رسالة خطأ حرفياً كما ظهرت (Windows أو Desktop أو `service.log`).

---

## 11. قائمة التحقق المتوقعة (Expected Checklist)

- [ ] Codespaces: `./build-native.sh` ينتج 3 مكتبات `.so` في `target/jniLibs`.
- [ ] Codespaces: `./gradlew --no-daemon testDebugUnitTest assembleDebug` → `BUILD SUCCESSFUL` + `app-debug.apk`.
- [ ] الهاتف: التطبيق يفتح، `Running`، `Listening on port <PORT> · AUTH required`، إشعار دائم.
- [ ] الشبكة: الكمبيوتر يصل للهاتف (Wi-Fi / USB tethering / ADB forward).
- [ ] الاقتران: `Pair phone` ينجح، الهاتف يظهر في `Paired phones (1)`، `Connected to ... ACTIVE`.
- [ ] الهاتف: `Paired computers: 1 · Active sessions: 1`.
- [ ] Remote Disk: Write / Read (النمط في hex) / Flush / Unmap ينجحون والعدّادات تتحرك.
- [ ] Encrypted Vault (اختياري): Create / Unlock / Write / Read / Flush / Lock.
- [ ] Gaming Mode (داخل Game Optimizer): الزر يحفظ القيمة في `config.json`؛ يستخدم نوم 1 ms تعاوني بدل 5 ms للـ bridge المتصل فقط (لا يحرق نواة CPU ولا يسرّع iSCSI).
- [ ] Game Optimizer — FPS Monitor (مع خدمة `LocalSystem` أو elevated وتطبيق DXGI/D3D9 حقيقي): `Start FPS monitor` → يظهر `RUNNING` وقراءات `Presented FPS`/`Frame interval`/`1% low` حقيقية لكل PID؛ `Stop FPS monitor`/مغادرة القسم/قطع الاتصال يوقف الجلسة؛ في console غير المرتفع تظهر `fps_monitor_unavailable` بصدق.
- [ ] Game Optimizer — Frame Lab (اختياري، دون اتصال): `Start`/`Stop`/`Reset` تعمل؛ القيم معروضة/مولّدة هي قياسات مخبر محلي فقط وليست FPS لعبة.
- [ ] Phone Resources (اختياري، على مسار مُركّب): نسخ/ضغط/فك ضغط/ذاكرة مع تحقق SHA-256 وتأكيد الحذف؛ لا تُختبر على هاتف حقيقي في هذا الجهاز.
- [ ] iSCSI: الزر → `LISTENING`، `127.0.0.1:3260`، `iqn.2026-01.local.hyperdrive:disk0`.
- [ ] Elevated: `QAddTargetPortal` ثم `QAddTarget` ثم `QLoginTarget` بلا أخطاء قاتلة؛ `SessionList` يُظهر جلسة.
- [ ] Disk Management: قرص `HYPERDRV`/`X Mobile Disk` بالحجم الصحيح → Online → Initialize GPT → NTFS → حرف قرص.
- [ ] نسخ ملف 64 MB: SHA-256 متطابقة + `Write-VolumeCache` ناجح + `Flushes` يزيد.
- [ ] `LogoutTarget` يزيل القرص، و`Turn iSCSI target off` → `DISABLED`.
- [ ] لا زيادة في `Rejected logins` أو `protocol errors` أثناء الاختبار الطبيعي.

---

## 12. القيود والملاحظات الأمنية (بصدق)

- **iSCSI بدون مصادقة (لا CHAP):** الهدف يستمع على loopback فقط (`127.0.0.1`) لكن أي عملية/مستخدم محلي يستطيع الاتصال به أثناء تفعيله. فعّله عند الحاجة فقط وأطفئه بعد الاستخدام؛ استخدم `iscsi_read_only: true` إن أردت مشاركة للقراءة فقط.
- **CRC32C ليس تشفيراً:** الـ digests تكشف التلف فقط؛ الأمان في مسار الهاتف هو TLS 1.3 + pinning (وHDP AUTH المقترح غير مُدقَّق أمنياً بعد).
- **هاتف واحد/جلسة واحدة عملياً:** الهدف يخدم SCSI بشكل تسلسلي لكل اتصال ويعيد استخدام اتصال HDP المشترك (mutex واحد)؛ لا MPIO ولا iSER ولا persistent reservations ولا iSCSI boot ولا ErrorRecoveryLevel>0.
- **لا write-back cache:** الكتابة متعددة القطع إذا فشلت في منتصفها قد تُبقي القطع السابقة مكتوبة على الهاتف رغم أن أمر SCSI يعيد CHECK CONDITION.
- **تشفير تخزين الهاتف:** المخازن الجديدة تُنشأ بصيغة format-v2 مشفّرة (AES-256-GCM) عبر JNI مع مفتاح حجم ملفوف بـAndroid Keystore؛ أما المخازن القديمة (format v1) فتبقى نصية وتُفتح دون ترحيل تلقائي، ومرتكزات التراجع/rekey غير موصولة بالتطبيق. تعديلات Kotlin/Java الأخيرة غير مترجمة وغير مختبرة على جهاز هنا (ولا اختبار Keystore/انقطاع طاقة حقيقي)، وقد يكون Keystore مدعوماً برمجياً فقط على بعض الأجهزة.
- **قيود Android المعروفة:** فتح الـ host قد يتم على الخيط الرئيسي؛ زر البدء يعتمد على صحة حقل السعة حتى لو كان المخزن موجوداً؛ `Erase local store` يمسح المفتاح الملفوف ويدوّر disk UUID في المصدر غير المترجم هنا؛ حذف بيانات التطبيق/إعادة تثبيته يغيّر هوية TLS ويبطل الاقترانات القديمة؛ لا توجد واجهة إلغاء صلاحية لكمبيوتر واحد (فقط `Forget all`) ولا قائمة جلسات نشطة مفصلة؛ لا يوجد release/R8/توقيع إنتاجي.
- **الدرايفر `HyperDriveVmd`:** مصدر مكتوب فقط، غير مبني بـ WDK حقيقي وغير مُتحقَّق منه؛ لا تستخدمه خارج VM اختباري.
- **لا أرقام أداء تخزين:** لا throughput/IOPS/زمن استجابة مُقاس؛ التوقع أن الأداء متواضع عبر Wi-Fi/Tethering؛ أي قياس تجريه هو قياس استكشافي أولي. أرقام `Frame Generation Lab` (مثلاً 2x: معروض `60.0 FPS`/مولّد `30.0–30.2 FPS`؛ و3x على 60Hz: معروض `60.0 FPS`/مولّد `60.5 FPS` مع 232 slot متخطى) هي قياسات لوحة المخبر الداخلية على CPU هذا الكمبيوتر فقط، وليست FPS لعبة ولا أداء تخزين ولا تشغيل GPU/هاتف.
- **Phone Resources ليست cache شفافة ولا حساباً على الهاتف:** العمليات الصريحة (نسخ، gzip عبر `flate2`، تصفح، حذف بعد تأكيد، ذاكرة `HyperDriveX-Cache` بحصة وإخلاء الأقدم) تجري على CPU/نظام ملفات هذا الكمبيوتر فوق مسار مُركّب مختار، بمسارات نسبية فقط ورفض traversal/symlinks؛ لم تُختبر على هاتف حقيقي/قرص هاتف عبر USB/Wi-Fi.
- **مراقب FPS (ETW present cadence) قياس حقيقي لكنه محدود:** يعتمد على أحداث `Microsoft-Windows-DXGI`/`Microsoft-Windows-D3D9` ويمثل معدل استدعاءات `Present` لكل عملية خلال نافذة متحركة 2000 ms؛ ليس زمن إطار GPU ولا scanout، وقد لا يرى Vulkan/OpenGL/بعض المسارات المحمية، ولا يستخدم injection/hook/anti-cheat bypass. جلسات ETW تحتاج `LocalSystem` أو Administrator مرتفعاً؛ في غير ذلك يعيد `fps_monitor_unavailable`، والمسار الموجب المرتفع مع لعبة حقيقية غير مُتحقَّق محلياً بعد. لا يبدأ تلقائياً ولا يعمل بعد مغادرة القسم/قطع الاتصال/إغلاق التطبيق/إيقاف الخدمة.
- **Frame Generation Lab ليس توليد إطارات لألعاب خارجية:** لا capture/hook/injection ولا anti-cheat/DRM bypass ولا motion vectors/AI/GPU/هاتف؛ مزج خطي يسبب ghosting، تحديث الشاشة قد يحدّ العرض، والـ slots المتخطاة لا تُحسب مولّدة.
- **مراجع:** [docs/ISCSI_TARGET.md](docs/ISCSI_TARGET.md) (الأقسام 7–9 للأمان والقيود وVerified vs Unverified)، [docs/KNOWN_LIMITATIONS.md](docs/KNOWN_LIMITATIONS.md)، [docs/SECURITY_MODEL.md](docs/SECURITY_MODEL.md)، [docs/INSTALLATION_GUIDE.md](docs/INSTALLATION_GUIDE.md)، [docs/TEST_RESULTS.md](docs/TEST_RESULTS.md)، [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md).

---

## 13. أوامر تحقق محلية (اختيارية على Windows)

للتحقق أن الكود المحلي سليم قبل/بعد التجربة:

```powershell
cd D:\HyperDriveX
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
# المتوقع: 415 passed, 0 failed, 0 ignored

# مجموعات iSCSI المركزة
cargo test -p hyperdrive-iscsi
cargo test -p hyperdrive-service --test iscsi
cargo test -p hyperdrive-control-api
cargo test -p hyperdrive-desktop

# مجموعات النقل الآمن والتشفير المركزة
cargo test -p hyperdrive-secure-transport
cargo test -p hyperdrive-encryption

# دخان console مع iSCSI على منفذ حر (لا يكتب iSCSI في config.json)
$dir = Join-Path $env:TEMP ("hdx-iscsi-smoke-" + [guid]::NewGuid().ToString("N").Substring(0,8))
.\target\release\hyperdrive-service.exe --console --data-dir $dir --bind-addr 127.0.0.1:0 --iscsi --iscsi-bind 127.0.0.1:0 --run-seconds 2
Remove-Item -Recurse -Force $dir
```

وصلت أول تجربة ميدانية (سجل الخدمة + التشخيصات) وحُدِّثت حالة "Verified vs Unverified" في `docs/ISCSI_TARGET.md` (القسم 9.1) و`README.md` و`docs/TEST_RESULTS.md` (القسم 5.1) بناءً على الأدلة الفعلية؛ أرسل البنود المتبقية من القسم 10 لاستكمال ما هو غير مُتحقَّق (نواتج Disk Management/NTFS الخام، TRIM/`unmaps`، إعادة الاتصال، Wi-Fi/Tethering، SCM، والقياسات).

---

## 14. فهرس الروابط

- [README](README.md) — نظرة عامة على المشروع
- [docs/ISCSI_TARGET.md](docs/ISCSI_TARGET.md) — هدف iSCSI (المرجع الرسمي)
- [docs/INSTALLATION_GUIDE.md](docs/INSTALLATION_GUIDE.md) — التثبيت والبناء
- [docs/SECURITY_MODEL.md](docs/SECURITY_MODEL.md) — نموذج الأمان
- [docs/KNOWN_LIMITATIONS.md](docs/KNOWN_LIMITATIONS.md) — القيود المعروفة
- [docs/TEST_RESULTS.md](docs/TEST_RESULTS.md) — نتائج الاختبارات
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — المعمارية
- [docs/AUDIT_AND_ROADMAP.md](docs/AUDIT_AND_ROADMAP.md) — تقرير التدقيق وخارطة الطريق (عربي)
- [android/README.md](android/README.md) — تطبيق الأندرويد
- [windows/README.md](windows/README.md) — مكونات Windows
- [driver/vm-test-plan.md](driver/vm-test-plan.md) — خطة اختبار الدرايفر في VM
