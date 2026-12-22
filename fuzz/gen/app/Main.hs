{-# LANGUAGE ApplicativeDo #-}

module Main (main) where

import FuzzGen.CType (x86_64)
import FuzzGen.Gen (GenConfig (..), defaultConfig)
import FuzzGen.Harness
import FuzzGen.Program
import Options.Applicative
import System.Exit (exitFailure, exitSuccess)
import System.IO (hPutStrLn, stderr)

data Command
  = Print Int Bool Bool GenConfig
  | Run RunOptions

main :: IO ()
main = do
  cmd <-
    execParser
      (info (commands <**> helper) (fullDesc <> progDesc "Random C program generator for differential-testing chellsey"))
  case cmd of
    Print seed probe expected cfg -> case generateSeed cfg seed of
      Left err -> hPutStrLn stderr ("generator error: " ++ err) >> exitFailure
      Right gr
        | expected -> either (\e -> hPutStrLn stderr e >> exitFailure) putStr (expectedOutput x86_64 (grProgram gr))
        | probe -> putStr (renderProbeProgram (grProbe gr))
        | otherwise -> putStr (renderProgram (grProgram gr))
    Run opts -> do
      tc <- loadToolchain
      ok <- runCampaign tc opts
      if ok then exitSuccess else exitFailure

commands :: Parser Command
commands =
  hsubparser
    ( command "print" (info printCmd (progDesc "Print the program for a seed (or its probe program, or its expected output)"))
        <> command
          "calibrate"
          (info (Run <$> runOpts (pure Calibrate)) (progDesc "Check the generator's model against gcc and clang"))
        <> command "chellsey" (info (Run <$> runOpts chellseyMode) (progDesc "Check chellsey against the interpreter"))
    )
  where
    chellseyMode =
      Chellsey
        <$> strOption
          ( long "cc"
              <> metavar "PATH"
              <> value "../../target/debug/chellsey"
              <> showDefault
              <> help "chellsey binary (the default is this checkout's debug build, seen from fuzz/gen)"
          )
        <*> many
          ( strOption
              ( long "flags"
                  <> metavar "FLAGS"
                  <> help "chellsey flag set to test (repeatable; defaults to -O0, -O2, -O2 spill-all, restricted3)"
              )
          )

printCmd :: Parser Command
printCmd =
  Print
    <$> seedOpt
    <*> switch (long "probe" <> help "print the _Generic type-probe program instead")
    <*> switch (long "expected" <> help "print the interpreter's expected output instead")
    <*> genConfig

seedOpt :: Parser Int
seedOpt =
  option
    auto
    (long "seed" <> metavar "N" <> value 1 <> showDefault <> help "program seed (campaigns use seed, seed+1, ...)")

genConfig :: Parser GenConfig
genConfig = do
  exprs <-
    option
      auto
      (long "exprs" <> metavar "N" <> value (cfgExprs defaultConfig) <> showDefault <> help "expressions per program")
  depth <-
    option
      auto
      (long "depth" <> metavar "N" <> value (cfgMaxDepth defaultConfig) <> showDefault <> help "maximum expression depth")
  skip <-
    option
      auto
      ( long "level2"
          <> metavar "P"
          <> value (cfgSkipToLevel2 defaultConfig)
          <> showDefault
          <> help "probability that a UB repair starts at level 2"
      )
  pure defaultConfig {cfgExprs = exprs, cfgMaxDepth = depth, cfgSkipToLevel2 = skip}

runOpts :: Parser Mode -> Parser RunOptions
runOpts mode =
  RunOptions
    <$> mode
    <*> seedOpt
    <*> option auto (long "count" <> metavar "K" <> value 100 <> showDefault <> help "number of programs")
    <*> option auto (long "jobs" <> metavar "J" <> value 8 <> showDefault <> help "parallel workers")
    <*> strOption (long "out" <> metavar "DIR" <> value "out" <> showDefault <> help "directory for programs and findings")
    <*> switch (long "keep" <> help "keep passing programs too")
    <*> (not <$> switch (long "no-clang" <> help "calibrate against gcc only"))
    <*> (not <$> switch (long "no-gcc-O2" <> help "skip the unsanitized gcc -O2 build"))
    <*> genConfig
    <*> option
      auto
      (long "minimize-budget" <> metavar "N" <> value 300 <> showDefault <> help "compiles allowed per minimization")
