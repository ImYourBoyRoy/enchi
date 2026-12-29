# ./locales/fa/errors.ftl
# Structured enchi-core errors. Placeholders are data, never translated tokens.

error-missing-home = enchi: نمی‌توان پوشهٔ خانه را برای ENCHI_ROOT تعیین کرد
error-invalid-directory = enchi: نمی‌توان پوشهٔ کاری را به `{ $path }` تغییر داد
error-invalid-version = enchi: نسخهٔ نامعتبر `{ $version }` در `{ $path }` نادیده گرفته شد
error-no-local-version = enchi: برای این پوشه نسخهٔ محلی پیکربندی نشده است
error-version-not-installed =
    enchi: نسخهٔ `{ $version }` نصب نشده است (تنظیم‌شده توسط { $origin })
    راهنما: برای نصب `enchi install { $version }` را اجرا کنید، یا برای دیدن نسخه‌های نصب‌شده `enchi versions` را اجرا کنید
error-unknown-config-key = enchi: کلید پیکربندی ناشناخته `{ $key }`
error-invalid-config-value = enchi: مقدار نامعتبر `{ $value }` برای کلید پیکربندی `{ $key }`
error-version-already-installed = enchi: نسخهٔ `{ $version }` از قبل نصب شده است
error-unknown-version = enchi: هیچ نسخهٔ شناخته‌شده‌ای با `{ $version }` مطابقت ندارد
error-unsupported-install-target = enchi: نصب `{ $version }` روی این سکو ممکن نیست؛ Enchi فقط CPython و PyPy را نصب می‌کند
error-missing-install-version = enchi: عملیات نصب دست‌کم به یک آرگومان نسخه نیاز دارد
error-checksum-mismatch =
    enchi: عدم تطابق چک‌سام برای `{ $url }` ({ $algorithm }): مقدار مورد انتظار { $expected } بود، اما { $actual } دریافت شد
    راهنمایی: چیزی نصب نشد. یک بار دیگر تلاش کنید؛ اگر تکرار شد، نسخهٔ دیگری از `enchi install --list` انتخاب کنید (چک‌سام‌های python.org برای بسیاری از نسخه‌ها تا 3.3 با فایل‌ها یکی نیست)
error-missing-checksum =
    enchi: دریافت چک‌سام ناشر برای `{ $source }` ممکن نیست
    راهنمایی: Enchi هرگز دانلودی را که نتواند تأیید کند نصب نمی‌کند؛ نسخهٔ دیگری از `enchi install --list` انتخاب کنید
error-io = { $message }
error-self-update-portable = enchi: خودبه‌روزرسانی فقط از نصب‌های قابل‌حمل پشتیبانی می‌کند که از `{ $expected }` اجرا شده باشند؛ فایل اجرایی فعلی `{ $current }` است
error-self-update-managed = enchi: این نصب توسط یک مدیر بسته ({ $source }) مدیریت می‌شود؛ با این دستور به‌روزرسانی کنید: { $command }
