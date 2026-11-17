class Svnui < Formula
  desc "Subversion with a real TUI: status, diff, commit, conflicts"
  homepage "https://gitcode.com/pjc/svnui"

  url "https://gitcode.com/pjc/svnui/releases/download/1.0.2/svnui-1.0.2-x86_64-apple-darwin.tar.gz"
  sha256 "795819fa134eca029b0fd737cee6c33d3ccceb11a6595a1e2901c58f07560245"

  license "MIT"

  depends_on :macos

  on_macos do
    if Hardware::CPU.arm?
      url "https://gitcode.com/pjc/svnui/releases/download/1.0.2/svnui-1.0.2-aarch64-apple-darwin.tar.gz"
      sha256 "7ff77a3021b77cb23f35a7b2f08f96cb5c7709f724b60df71ed4d3566d423bfa"
    end
  end

  def install
    bin.install "svnui"
  end

  test do
    assert_match "1.0.2", shell_output("#{bin}/svnui --version")
  end
end
