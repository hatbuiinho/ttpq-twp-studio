# Đóng gói bản cập nhật TTPQ Studio

Mở **TTPQ Studio → Kiểm tra cập nhật…** trên macOS và Windows. Studio đợi bạn lưu tài liệu và hoàn tất phiên chat trước khi khởi động lại để cài đặt.

Mặc định, tài nguyên đi kèm gói gồm logo và giấy phép. Thêm `--include-bundled-skills` nếu bộ skill và mẫu dự án đã được phép phân phối cùng bản phát hành.

## macOS arm64

Chuẩn bị binary release của Studio, thư mục `Contents/Resources` từ gói phát hành hiện tại và [Sparkle 2.11.1](https://github.com/sparkle-project/Sparkle/releases/tag/2.11.1) đã giải nén. Dùng chính thư mục Sparkle này cho cả bước đóng gói và bước ký.

Dùng `generate_keys --account local.ttpq.studio.updates` để lấy public key của kênh phát hành. Khóa riêng nằm trong Keychain. Giữ bản sao dự phòng của khóa riêng ở nơi an toàn, bên ngoài repo và máy chủ phát hành. Giữ nguyên cặp khóa cho các bản tiếp theo. Tăng cả số phiên bản và số build.

```sh
python3 studio-combined/package-sparkle-mac.py \
  --binary "$STUDIO_BINARY" --resources "$STUDIO_RESOURCES" \
  --sparkle "$SPARKLE_DIR" --public-key "$SPARKLE_PUBLIC_KEY" \
  --feed-url https://github.com/hatbuiinho/ttpq-twp-studio/releases/latest/download/appcast.xml \
  --version 0.4.28 --build 34 --include-bundled-skills --output dist/macos

"$SPARKLE_DIR/bin/generate_appcast" \
  --account local.ttpq.studio.updates --embed-release-notes --maximum-deltas 0 \
  --download-url-prefix https://github.com/hatbuiinho/ttpq-twp-studio/releases/download/v0.4.28/ \
  dist/macos

"$SPARKLE_DIR/bin/sign_update" --verify --account local.ttpq.studio.updates dist/macos/appcast.xml
```

Đính kèm ZIP và `appcast.xml` đã ký vào cùng GitHub Release ổn định `v0.4.28`. URL `releases/latest/download/appcast.xml` cần có hiệu lực ở mọi release ổn định, kể cả khi bản đó chỉ đổi Windows. Gửi lại appcast đã ký với URL của gói macOS hiện hành trong trường hợp đó. Khi cần nhập ghi chú phát hành macOS, đặt tệp HTML có cùng tên với ZIP, đổi đuôi thành `.html`, trước khi chạy `generate_appcast`.

Bản Studio trước khi tích hợp Sparkle cần được thay một lần bằng ZIP mới. Gói macOS ký ad-hoc và dùng chữ ký EdDSA của dự án cho feed và ZIP. Việc mở bản tải từ Internet vẫn chịu Gatekeeper của macOS.

## Windows x64

Chuẩn bị binary release Windows, thư mục tài nguyên Studio và [Velopack CLI 1.2.161](https://docs.velopack.io/getting-started/rust).
Build binary từ crate `studio-combined` để nhúng manifest Common Controls v6. Khi cross-compile cho Windows GNU, đặt `WINDRES` trỏ đến trình biên dịch resource của toolchain đích, ví dụ `x86_64-w64-mingw32-windres`.

```sh
dotnet tool install --global vpk --version 1.2.161
python3 studio-combined/package-velopack-windows.py \
  --binary "$STUDIO_WINDOWS_EXE" --resources "$STUDIO_RESOURCES" \
  --version 0.4.28 --include-bundled-skills --output dist/windows
```

Đính kèm `*-Setup.exe`, gói `*-full.nupkg` và `releases.win-x64.json` vào GitHub Release ổn định. Studio cần được cài qua Setup một lần để tạo thông tin phiên bản và updater. Gói thử dùng ID cài đặt riêng và thư mục feed cục bộ. Windows kiểm tra SHA-256 của gói theo feed. Bộ cài hiện chưa ký Authenticode nên Windows có thể hiển thị cảnh báo SmartScreen.

### Thử cập nhật trên Windows

1. Giải nén bộ thử. Chạy `TTPQStudioUpdaterTrial-win-x64-Setup.exe` để cài 0.4.28, rồi đóng Studio nếu cửa sổ tự mở.
2. Mở PowerShell tại thư mục đã giải nén và chạy hai dòng sau.

   ```powershell
   $env:TTPQ_VELOPACK_TEST_FEED = (Resolve-Path .\feed).Path
   & "$env:LOCALAPPDATA\TTPQStudioUpdaterTrial\current\ttpq-studio-spike.exe"
   ```

3. Chọn **TTPQ Studio → Kiểm tra cập nhật…**. Studio hiển thị bản 0.4.29. Chọn **Tải bản mới**, rồi **Cài đặt và mở lại**.
4. Sau khi Studio mở lại, kiểm tra lần nữa với cùng nguồn cục bộ. Mục cập nhật sẽ báo đã ở bản mới nhất. Nếu cần mở lại bằng PowerShell, dùng lệnh bước 2. Hai bản thử dùng cùng binary với metadata phiên bản khác nhau để kiểm tra riêng luồng updater.

   Có thể kiểm tra phiên bản đã cài bằng PowerShell. Kết quả cần là `<version>0.4.29</version>`.

   ```powershell
   Select-String -Path "$env:LOCALAPPDATA\TTPQStudioUpdaterTrial\current\sq.version" -Pattern '<version>'
   ```
