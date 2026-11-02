class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/0.8.1/svnui-0.8.1-x86_64-apple-darwin.tar.gz"
  sha256 "764506628d3c13f10a4eacdfd5856a2a0a4ef24c12daa1cae189cf0a29a029c9"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/0.8.1/svnui-0.8.1-aarch64-apple-darwin.tar.gz"
      sha256 "eb04eb44c74d074dcc8344f60d4bda348b0215b27075b4cdb4b94b0a9359790b"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "0.8.1", shell_output("#{bin}/svnui --version")
  end
end
