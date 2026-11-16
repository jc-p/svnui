class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/1.0.1/svnui-1.0.1-x86_64-apple-darwin.tar.gz"
  sha256 "acf9a6b65b0ff33ccc69a847384e3122550dd34ee87aa64b47b5062c09d10a0e"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/1.0.1/svnui-1.0.1-aarch64-apple-darwin.tar.gz"
      sha256 "4d0a7ab85771bf789bb35b4cf56224e5891de7ad794f6add86d3d4d927812a9b"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "1.0.1", shell_output("#{bin}/svnui --version")
  end
end
