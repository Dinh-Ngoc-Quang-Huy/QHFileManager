<p align="center"><img src="crates/app/assets/brand/arke.svg" width="96" alt="QHFileManager logo"></p>

<h1 align="center">QHFileManager</h1>

<p align="center"><b>Trình quản lý file hai khung cho Windows, giao diện kiểu OneCommander.</b><br>
Dựa trên <a href="https://github.com/Koimsurai/Arke">Arke</a> của Koimsurai: viết bằng Rust, vẽ bằng GPU, một file exe.</p>

<p align="center">
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-c2410c" alt="Windows 10 và 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-c2410c" alt="AGPL-3.0"></a>
  <img src="https://img.shields.io/badge/d%E1%BB%B1a%20tr%C3%AAn-Arke%200.14.1-c2410c" alt="Dựa trên Arke 0.14.1">
</p>

<p align="center"><b>Tiếng Việt</b> · <a href="#english">English</a></p>

---

## Giới thiệu

QHFileManager là bản tuỳ biến của [Arke](https://github.com/Koimsurai/Arke), một trình quản lý file
nhanh, không bao giờ đứng hình kể cả với thư mục hàng trăm nghìn file. Bản này giữ toàn bộ tính năng
của Arke và thêm một giao diện quen thuộc với người dùng OneCommander: hai khung song song, cột tuổi
file có màu, nền đen tuyền và chữ nhỏ gọn.

Mọi tính năng gốc của Arke (tìm kiếm tức thì toàn ổ đĩa, tab, workspace, xem trước, so sánh thư mục,
không telemetry...) vẫn còn nguyên. Xem mô tả đầy đủ trong [README của Arke](README.arke.md).

## Điểm khác so với Arke

| Tính năng | Mô tả |
| --- | --- |
| **Hai khung (Dual-pane)** | Mỗi bên có dải tab riêng, nằm ngay trên thanh tiêu đề. Mở cùng một thư mục ở nhiều tab được. |
| **Cột Age** | Thời gian kể từ lần sửa cuối (`49'`, `5 h 21'`, `12 d`, `4 M`, `1.2 y`), trên ô màu từ cam (vừa sửa) đến xanh dương (hơn một năm). |
| **Dark AMOLED** | Kiểu tối thứ ba: nền đen tuyền `#000000`, cửa sổ màu đặc để chữ nét hơn. |
| **Cỡ chữ 12–16 px** | Chọn cỡ chữ chính, các chữ khác đổi theo tỷ lệ; chiều cao hàng chỉnh riêng. |
| **Sidebar dạng thẻ** | Ổ đĩa, This PC, Cloud, Favorites, History tách thành từng thẻ, kèm icon thật của Windows. |
| **Icon Windows** | Icon file và thư mục lấy từ Windows, giống File Explorer. |
| **Thẻ màu cho thư mục** | Gắn màu Kiến trúc, Kết cấu, MEP… cho thư mục (chuột phải → **Phân loại**); màu hiện ở tab, đường dẫn, cột trái và danh sách, thư mục con tự theo. |
| **Đường dẫn gọn** | `\ G: \ Projects \ 2026 \`, chữ nhỏ, dấu `\` sát nhau để hiện được đường dẫn dài; chỉnh được cỡ chữ và khoảng cách dấu `\`. |
| **Tìm kiếm bằng kính lúp** | Ô tìm kiếm thu thành nút kính lúp (hoặc `Ctrl+F`), nhường chỗ cho tab. |
| **Downloads theo ngày** | Thư mục Downloads luôn nhóm theo ngày tải (Hôm nay, Hôm qua, Tuần này...), dù sắp xếp theo cột nào. |
| **Ẩn nút trên thanh khung** | Bỏ các nút Paste, New folder, Preview, Split để ô đường dẫn dài hơn (chuột phải lên nút → Hide). |
| **Đường dẫn 2 hàng ổn định** | Đường dẫn dài tự xuống dòng để luôn thấy đủ; mặc định giữ sẵn 2 hàng (chỉ giãn thêm khi tới 3 hàng) để danh sách file không bị giật lên xuống khi chuyển thư mục hay sửa đường dẫn. |
| **Đổi tên hàng loạt nâng cao** | Chọn nhiều file rồi bấm `Ctrl+M` (giao diện kiểu PowerToys PowerRename): hỗ trợ tìm/thay thế, Regex, đánh số thứ tự, chèn ngày giờ, đổi kiểu chữ, xem trước trực tiếp và bảng Hướng dẫn tiếng Việt kèm 11 ví dụ bấm thử ngay. |
| **Xem dung lượng ổ đĩa (kiểu WizTree)** | Quét đa luồng nhanh ổ đĩa/thư mục, hiển thị cây thư mục kèm `%`, bảng phân loại theo định dạng lớn nhất, danh sách file lớn nhất, bản đồ Treemap vẽ từng file tô theo màu định dạng, rê chuột xem preview, bấm nhảy thẳng tới file và xoá nhanh vào Thùng rác. |
| **Bấm chậm để đổi tên** | Bấm vào một hàng đã chọn (ở bất kỳ cột nào trong chế độ Details) lần nữa là đổi tên, như File Explorer. |
| **Dọn file rác** | Chuột phải lên thư mục → **Dọn file rác…**: liệt kê các file `.bak`, `.log`, `.tmp`... trong thư mục và thư mục con để xoá một lần. |
| **Thêm đuôi vào danh sách rác** | Chuột phải lên một file → **Thêm ".bak" vào file rác** (bấm lại để bỏ ra). |
| **Quản lý danh sách rác** | Trong **Settings › File operations**, mỗi đuôi là một nút `× .bak` bấm để bỏ; gõ đuôi mới rồi Enter để thêm. |
| **Tiếng Việt** | Toàn bộ giao diện có tiếng Việt (Settings › General › Language), cùng 14 ngôn ngữ khác của Arke. |
| **Tự cập nhật** | App tự kiểm tra bản mới trên [Releases](https://github.com/Dinh-Ngoc-Quang-Huy/QHFileManager/releases), tải ngầm, và cài đè khi bạn đóng app. Mỗi bản được ký số riêng, app chỉ cài bản có chữ ký đúng. |

Lần mở đầu tiên, QHFileManager bật sẵn tất cả các tuỳ chọn trên. Bạn chỉnh lại được trong
**Settings › Appearance** và **Settings › View**.

## Tải và cài đặt

Tải ở trang [Releases](https://github.com/Dinh-Ngoc-Quang-Huy/QHFileManager/releases):

- **`QHFileManager-<phiên bản>-setup.exe`**: file cài. Mặc định cài cho mọi người dùng vào
  `C:\Program Files\QHFileManager` (cần quyền quản trị); hộp thoại đầu cho chọn cài riêng cho
  mình vào `%LOCALAPPDATA%\Programs` (không cần quyền quản trị). Gỡ trong Settings › Apps.
- **`QHFileManager-<phiên bản>.exe`**: bản chạy thẳng, không cần cài.

Từ bản **1.0.0**, QHFileManager tự cập nhật: khoảng mỗi giờ app xem Releases có bản mới không, tải
về ngầm, kiểm tra chữ ký rồi cài đè khi bạn đóng app (lần mở sau là bản mới). Tắt được trong
**Settings › Updates**. Bản cài vào Program Files sẽ hỏi quyền quản trị (UAC) mỗi lần cập nhật. Các
bản trước 1.0.0 không tự cập nhật: cài bản 1.0.0 bằng tay một lần.

Yêu cầu Windows 10 (1809) trở lên, bản 64-bit.

> [!NOTE]
> File chưa được ký số nên Windows có thể hiện "Windows protected your PC". Bấm **More info → Run
> anyway** để chạy.

QHFileManager cài song song với Arke được. Cài đặt lưu chung ở `%APPDATA%\Arke`.

## Build từ mã nguồn

Cần [Rust](https://rustup.rs) (bản stable) và Visual Studio Build Tools (C++).

```powershell
git clone https://github.com/Dinh-Ngoc-Quang-Huy/QHFileManager.git
cd QHFileManager
cargo build --release --bin QHFileManager
```

File chạy nằm ở `target\release\QHFileManager.exe`. Bản build tay không tự kiểm tra cập nhật.

### Phát hành bản mới (cho người giữ repo)

```powershell
.\tools\phat-hanh.ps1 -Version 1.0.2 -Notes "Sửa lỗi ..."
```

Script build bản release (có địa chỉ repo để tự cập nhật), tạo file cài, ký từng file bằng khoá
riêng `%USERPROFILE%\.qhfilemanager\update-signing.key` (không nằm trong repo, nhớ sao lưu) rồi đăng
lên Releases bằng `gh` (cần `gh auth login`). Thêm `-NoUpload` để chỉ build và ký, file nằm trong
`dist-qh\<phiên bản>`. Phiên bản mới phải lớn hơn bản trước thì các máy mới nhận.

Tạo file cài (cần [Inno Setup 6](https://jrsoftware.org/isdl.php)):

```powershell
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /DAppVersion=1.0.2 /DSourceExe=..\target\release\QHFileManager.exe /Odist installer\qhfilemanager.iss
```

## Cập nhật theo Arke

Code của QHFileManager nằm trên lịch sử git của Arke, nên khi Arke ra bản mới có thể gộp vào:

```powershell
git remote add upstream https://github.com/Koimsurai/Arke.git
git fetch upstream --tags
git merge v0.13.0   # thay bằng phiên bản mới nhất của Arke
```

Nếu chỗ Arke sửa trùng với chỗ QHFileManager sửa, git sẽ báo xung đột cần sửa tay trước khi build.

## Giấy phép và ghi nguồn

QHFileManager được phát hành theo giấy phép [GNU AGPL-3.0](LICENSE), giống Arke.

- **Arke** © Koimsurai và những người đóng góp: <https://github.com/Koimsurai/Arke>
- Các thay đổi của QHFileManager © Quang Huy.

Theo AGPL-3.0, ai nhận được bản QHFileManager (exe hoặc file cài) đều có quyền lấy mã nguồn tương ứng
tại repo này. Thư viện bên thứ ba và giấy phép của chúng: xem [README của Arke](README.arke.md#acknowledgements).

---

<a id="english"></a>

## English

**QHFileManager** is a customized build of [Arke](https://github.com/Koimsurai/Arke), the fast,
GPU-rendered file explorer for Windows by Koimsurai. It keeps everything Arke does and adds a
OneCommander-like look: two panes with their own tabs in the title bar, a colored Age column, a
pure black "Dark AMOLED" style, a 12–16 px text size setting, a card sidebar with Windows icons, a
compact path bar that keeps two lines by default (wrapping further from line 3 on without shifting the file list), search behind a magnifier button, Downloads grouped by date, slow-click
rename, PowerRename-style batch rename (`Ctrl+M`) with 11 interactive Vietnamese examples, a WizTree-style disk usage analyzer (folder tree, largest extensions, biggest files, extension-colored file treemap with hover preview and quick delete), "Clean up junk files" (with a right-click "add this extension" and a chip list in Settings), a
Vietnamese translation, and signed automatic updates from this repo's Releases (from 1.0.0 on). A
first run starts with all of these on.

Download the installer or the portable exe from
[Releases](https://github.com/Dinh-Ngoc-Quang-Huy/QHFileManager/releases), or build it with
`cargo build --release --bin QHFileManager`. Licensed under [AGPL-3.0](LICENSE), like Arke; see
[Arke's README](README.arke.md) for its full feature list, FAQ and acknowledgements.
