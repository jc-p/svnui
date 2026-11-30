class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/1.0.4/svnui-1.0.4-x86_64-apple-darwin.tar.gz"
  sha256 "30bb5d9fee0e5fa567a1f9f778ab94574bd940b32dacf5ecff8c629bf9d1d4e9"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/1.0.4/svnui-1.0.4-aarch64-apple-darwin.tar.gz"
      sha256 "2cf5ae1cb5b569e9475f822129eb1bb180ebc4d82b5453d3445a73624d8cf996"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "1.0.4", shell_output("#{bin}/svnui --version")
  end
end
