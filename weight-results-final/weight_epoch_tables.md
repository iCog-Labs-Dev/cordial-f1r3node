# weight_epoch results

Middle estimates in milliseconds.

## stage

| setup | reputation_update | weight_snapshot | epoch_prepare | epoch_persist | reputation_commit | epoch_install | penalty_admission |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| v4_no_change | 0.006872 | 0.0004328 | 7.511 | 2.822 | 5.238 | 11.28 | - |
| v4_update | 0.006027 | 0.0004497 | 3.165 | 2.586 | 6.32 | 4.427 | - |
| v4_update_skewed | 0.006992 | 0.0004389 | 2.975 | 2.592 | 5.24 | 4.855 | - |
| v4_exclude_1 | 0.0125 | 0.0004906 | 7.24 | 2.718 | 5.615 | 10.27 | 1.9 |
| v4_exclude_2 | 0.01554 | 0.0004448 | 7.653 | 2.705 | 25.72 | 11.17 | 3.642 |
| v10_no_change | 0.09586 | 0.001509 | 49.48 | 2.366 | 4.992 | 69.47 | - |
| v10_update | 0.05884 | 0.001472 | 43.92 | 2.41 | 5.495 | 58.91 | - |
| v10_update_skewed | 0.07236 | 0.001521 | 37.13 | 2.095 | 5.48 | 52.69 | - |
| v10_exclude_1 | 0.05927 | 0.001425 | 50.96 | 9.571 | 4.916 | 84.5 | 1.829 |
| v10_exclude_2 | 0.07376 | 0.001571 | 49.5 | 1.908 | 4.438 | 63.41 | 3.755 |

## rating_volume

| setup | ratings_to_weights |
| --- | ---: |
| v4_r4 | 0.00501 |
| v4_r8 | 0.005342 |
| v4_r9 | 0.006131 |
| v10_r10 | 0.009216 |
| v10_r50 | 0.041 |
| v10_r81 | 0.05357 |

## ordering, 2 extra waves

| setup | old_weights_first | old_weights_repeat | new_weights_first | new_weights_repeat |
| --- | ---: | ---: | ---: | ---: |
| v4_no_change | 18.65 | 0.01625 | 17.08 | 15.69 |
| v4_update | 6.69 | 0.0146 | 10.7 | 9.19 |
| v4_update_skewed | 5.946 | 0.02569 | 17.57 | 9.177 |
| v4_exclude_1 | 8.974 | 0.01569 | 16.12 | 14.83 |
| v4_exclude_2 | 5.958 | 0.01382 | 16.39 | 13.67 |
| v10_no_change | 123 | 0.03814 | 149.6 | 188.8 |
| v10_update | 60.18 | 0.03533 | 82.97 | 92.98 |
| v10_update_skewed | 99.37 | 0.03452 | 96.08 | 157.6 |
| v10_exclude_1 | 69.8 | 0.05379 | 99.62 | 98.67 |
| v10_exclude_2 | 71.92 | 0.03935 | 101.8 | 99.36 |

## core cache, 2 extra waves

| setup | finality_old | finality_new | cache_after_weight_change | cache_hit |
| --- | ---: | ---: | ---: | ---: |
| v4_no_change | 2.424 | 2.172 | 2.517 | 2.366 |
| v4_update | 2.766 | 1.899 | 7.207 | 1.891 |
| v4_update_skewed | 1.808 | 1.605 | 7.109 | 2.248 |
| v4_exclude_1 | 1.474 | 1.588 | 10.6 | 1.748 |
| v4_exclude_2 | 2.764 | 1.062 | 10.94 | 1.087 |
| v10_no_change | 33.67 | 18.02 | 18.37 | 20.07 |
| v10_update | 18.68 | 20.47 | 73.2 | 18.3 |
| v10_update_skewed | 19.02 | 18.8 | 67.41 | 16.83 |
| v10_exclude_1 | 19.44 | 16.88 | 73.36 | 18.81 |
| v10_exclude_2 | 27.53 | 19.84 | 72.83 | 19.36 |

## ordering, 6 extra waves

| setup | old_weights_first | old_weights_repeat | new_weights_first | new_weights_repeat |
| --- | ---: | ---: | ---: | ---: |
| v4_no_change | 29.83 | 0.0212 | 40.33 | 42.11 |
| v4_update | 26.57 | 0.02089 | 27.45 | 60.23 |
| v4_update_skewed | 40.97 | 0.02501 | 26.99 | 52.9 |
| v4_exclude_1 | 34.63 | 0.02199 | 33.32 | 34.47 |
| v4_exclude_2 | 7.293 | 0.01507 | 19.55 | 18.58 |
| v10_no_change | 225.1 | 0.05442 | 269.6 | 289.7 |
| v10_update | 221.8 | 0.05735 | 391.3 | 261.1 |
| v10_update_skewed | 350.9 | 0.05181 | 236.8 | 248.1 |
| v10_exclude_1 | 152.7 | 0.05385 | 193.8 | 195.5 |
| v10_exclude_2 | 123.6 | 0.04713 | 172.4 | 164.5 |

## core cache, 6 extra waves

| setup | finality_old | finality_new | cache_after_weight_change | cache_hit |
| --- | ---: | ---: | ---: | ---: |
| v4_no_change | 4.287 | 4.896 | 4.54 | 3.856 |
| v4_update | 3.372 | 3.041 | 43.01 | 3.105 |
| v4_update_skewed | 3.087 | 3.279 | 27.93 | 3.357 |
| v4_exclude_1 | 2.519 | 2.426 | 24.2 | 2.477 |
| v4_exclude_2 | 4.848 | 1.382 | 14.65 | 1.33 |
| v10_no_change | 34.69 | 34.75 | 37.45 | 37.09 |
| v10_update | 36.98 | 42.78 | 242.3 | 33.52 |
| v10_update_skewed | 77.8 | 32.78 | 228.9 | 37.6 |
| v10_exclude_1 | 27.19 | 25.82 | 164.3 | 30.92 |
| v10_exclude_2 | 21.82 | 21.97 | 136.8 | 19.43 |

## activation

| setup | activate | new_blocks_cache_kept | new_blocks_invalidated | repeat_query |
| --- | ---: | ---: | ---: | ---: |
| v4_no_change | 8.73 | 6.485 | 9.463 | 0.01262 |
| v4_update | 8.053 | 4.388 | 6.242 | 0.009951 |
| v4_update_skewed | 4.449 | 4.702 | 5.968 | 0.01468 |
| v4_exclude_1 | 9.514 | 5.759 | 8.902 | 0.01128 |
| v4_exclude_2 | 9.099 | 4.227 | 12.48 | 0.01089 |
| v10_no_change | 46.3 | 79.61 | 67.89 | 0.03326 |
| v10_update | 73.55 | 40.13 | 115.4 | 0.02611 |
| v10_update_skewed | 40.02 | 43.19 | 62.71 | 0.02999 |
| v10_exclude_1 | 46.35 | 45.13 | 67.17 | 0.06175 |
| v10_exclude_2 | 50.64 | 51.05 | 58.8 | 0.03144 |

## end_to_end

| setup | ratings_to_ordering |
| --- | ---: |
| v4_no_change | 38.87 |
| v4_update | 21.38 |
| v4_update_skewed | 14.64 |
| v4_exclude_1 | 39.23 |
| v4_exclude_2 | 51.34 |
| v10_no_change | 356 |
| v10_update | 153.9 |
| v10_update_skewed | 164.1 |
| v10_exclude_1 | 242.8 |
| v10_exclude_2 | 214.9 |
